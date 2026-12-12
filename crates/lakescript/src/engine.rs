//! The public way to run Lakescript, for `lks` and for any program that
//! embeds it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::diagnostic::Diagnostic;
use crate::host::{Host, ScriptState};
use crate::interpreter::Interpreter;
use crate::modules::Loader;
use crate::modules::Globals;
use crate::value::{Function, NativeContext, NativeError, NativeFunction, NativeResult, Value};

/// How a script ended, when it didn't fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It ran to the end.
    Finished,
    /// It called `exit()` with this code.
    Exit(i32),
}

impl Outcome {
    /// The exit code for the process: `0`, or the code given to `exit()`.
    pub fn code(self) -> i32 {
        match self {
            Outcome::Finished => 0,
            Outcome::Exit(code) => code,
        }
    }
}

/// Runs scripts. Every engine is independent: they share nothing, and a
/// script never changes the real process's folder or environment.
///
/// ```
/// use lakescript::{Engine, CapturedOutput};
///
/// let output = CapturedOutput::new();
/// let mut engine = Engine::with_output(output.clone());
/// engine.run("outln(f\"{1 + 2}\");").unwrap();
/// assert_eq!(output.text(), "3\n");
/// ```
pub struct Engine {
    pub(crate) globals: Rc<Globals>,
    pub(crate) host: Host,
    pub(crate) stack_budget: usize,
    /// Whether scripts are type checked before they run.
    check_types: bool,
    /// The signatures of the built-in methods and the standard library, read the first time they're needed.
    prelude: Option<Rc<crate::checker::prelude::Prelude>>,
    check_state: crate::checker::State,
    /// Every error of the last check, when it had any *(see `errors`)*.
    errors: Vec<Diagnostic>,
    /// The warnings of the last check *(see `warnings`)*.
    warnings: Vec<Diagnostic>,
    check_cache: HashMap<PathBuf, Result<crate::checker::prelude::ModuleSig, Diagnostic>>,
    check_classes: HashMap<(PathBuf, String), crate::checker::types::ClassRef>,
    check_declared: HashMap<PathBuf, crate::checker::prelude::ModuleSig>,
    /// Whether the last check was of the script as a module *(see `check`)*.
    checked_as_module: bool,
    /// Functions registered by the program embedding Lakescript. The checker knows nothing about their types.
    host_functions: Vec<String>,
    builtins_ready: bool,
    /// Whether checks note what they find about each name *(see `set_names`)*.
    record_names: bool,
    found: Vec<crate::checker::names::Found>,
    /// The script of the last check, to find its names in.
    checked_source: String,
    /// Where the next checks look for what can be written *(see `set_completion`)*.
    completion: Option<crate::checker::complete::Request>,
    /// At the prompt, the statement whose value is shown *(see `run_interactive`)*.
    keep_value: Option<crate::token::Span>,
    /// Checking a line of the prompt, where declaring a name again replaces it.
    redeclare: bool,
}

/// What a line of the prompt gave *(see `Engine::run_interactive`)*.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    /// The value, written like inside a list *(i.e. `'abc'`, `[1, 2]`)*.
    pub value: String,
    /// Its type, as the checker found it *(i.e. `list<number>`)*.
    pub ty: String,
}

/// Frees what its scripts declared: the top level of the script and of every
/// module it loaded *(see `Globals::clear`)*. Data that refers to itself
/// *(i.e. a list inside itself)* is the only thing left behind.
impl Drop for Engine {
    fn drop(&mut self) {
        self.host.state.remove_test_dirs();
        let loader = &mut self.host.loader;
        let modules: Vec<Rc<crate::modules::Module>> =
            loader.cache.drain().map(|(_, m)| m).chain(loader.std_cache.drain().map(|(_, m)| m)).chain(loader.in_progress.drain().map(|(_, m)| m)).collect();
        for (_, globals, _) in loader.pending.drain(..) {
            globals.clear();
        }
        for module in modules {
            module.globals.clear();
        }
        self.globals.clear();
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    /// An engine connected to the process's stdin, stdout and stderr, like `lks`.
    pub fn new() -> Self {
        // Like Python: on a terminal each line is written at once, and into a
        // pipe or a file output waits in a buffer, which is many times faster.
        // It's written before the script reads stdin, asks something or runs
        // a command, and when it ends. stderr never waits.
        let output: Box<dyn Write> = if std::io::stdout().is_terminal() {
            Box::new(std::io::stdout())
        } else {
            Box::new(std::io::BufWriter::with_capacity(8192, std::io::stdout()))
        };
        let mut engine = Self::build(output, Box::new(std::io::stderr()));
        engine.host.input = Box::new(std::io::BufReader::new(std::io::stdin()));
        engine.host.input_piped = !std::io::stdin().is_terminal();
        engine.host.inherit_stdio = true;
        engine
    }

    /// An engine that writes what scripts print to `output`. Its stderr is
    /// the process's, and its stdin is empty.
    pub fn with_output(output: impl Write + 'static) -> Self {
        Self::build(Box::new(output), Box::new(std::io::stderr()))
    }

    fn build(output: Box<dyn Write>, error: Box<dyn Write>) -> Self {
        let globals = Rc::new(Globals::default());
        let host = Host {
            output,
            error,
            input: Box::new(std::io::empty()),
            input_piped: true,
            inherit_stdio: false,
            exit_allowed: true,
            regexes: HashMap::new(),
            strings: Default::default(),
            state: ScriptState::new(),
            loader: Loader::new(),
            builtins: Vec::new(),
            builtin_names: HashMap::new(),
            rng: crate::host::seed(),
            interrupt: Default::default(),
        };
        let mut engine = Engine {
            globals,
            host,
            stack_budget: 1024 * 1024,
            check_types: true,
            prelude: None,
            check_state: Default::default(),
            errors: Vec::new(),
            warnings: Vec::new(),
            check_cache: HashMap::new(),
            check_classes: HashMap::new(),
            check_declared: HashMap::new(),
            checked_as_module: false,
            host_functions: Vec::new(),
            builtins_ready: false,
            record_names: false,
            found: Vec::new(),
            checked_source: String::new(),
            completion: None,
            keep_value: None,
            redeclare: false,
        };
        engine.register_builtins();
        engine.builtins_ready = true;
        engine
    }

    /// A flag that, set from anywhere *(i.e. a handler of Ctrl+C on another
    /// thread)*, makes the script throw an `Interrupted` where it is, at the
    /// next turn of a loop or call. `lks` and `ferry` set it on Ctrl+C. The
    /// library never handles signals itself, so the program embedding it decides.
    pub fn interrupt_flag(&self) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        self.host.interrupt.clone()
    }

    /// Uses this flag instead of its own, so several engines can share one
    /// handler of Ctrl+C *(i.e. `ferry test`, with an engine for each file)*.
    pub fn set_interrupt_flag(&mut self, flag: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.host.interrupt = flag;
    }

    /// Whether scripts are type checked before they run. It's on by default.
    /// Since types never change what the code does, a script that passed the
    /// check behaves the same without it.
    pub fn set_type_check(&mut self, check: bool) {
        self.check_types = check;
    }

    /// Where `err` and `errln` write.
    pub fn set_error_output(&mut self, error: impl Write + 'static) {
        self.host.error = Box::new(error);
    }

    /// What `std/io` reads. `piped` is what `io::piped?()` answers.
    pub fn set_input(&mut self, input: impl BufRead + 'static, piped: bool) {
        self.host.input = Box::new(input);
        self.host.input_piped = piped;
    }

    /// The command-line arguments, for `process::args()`.
    pub fn set_args(&mut self, args: Vec<String>) {
        self.host.state.args = args;
    }

    /// Whether `exit()` may stop a script. When it's not allowed, `exit()`
    /// throws an exception instead. It's allowed by default.
    pub fn set_exit_allowed(&mut self, allowed: bool) {
        self.host.exit_allowed = allowed;
    }

    /// Adds a folder where `use` looks for modules, after the ones added before.
    pub fn add_module_root(&mut self, folder: impl Into<PathBuf>) {
        self.host.loader.roots.push(folder.into());
    }

    /// Leaves a module of the standard library out *(i.e. `"std/process"`)*,
    /// so scripts can't `use` it.
    pub fn disable_module(&mut self, name: &str) {
        self.host.loader.disabled.insert(name.to_string());
    }

    /// How many bytes of stack a script may use before it stops with a "too
    /// many nested calls" or "nested too deeply" error, instead of overflowing
    /// the stack and crashing the program. The default, 1 MB, is safe on
    /// threads with a stack of 2 MB or more. The stack is used to read deeply
    /// nested code and when Rust code calls a script's function *(i.e.
    /// `.map()`)*. Calls between a script's functions don't use it, but their
    /// depth is limited by this too: one call for every 64 bytes, from 256 up
    /// to 100,000.
    pub fn set_stack_budget(&mut self, bytes: usize) {
        self.stack_budget = bytes;
    }

    /// Adds a function that scripts can call. Returning `Err` throws an
    /// exception in the script: a plain message is an `Exception`, and a
    /// `NativeError` can choose the kind *(i.e. `ValueError`)*.
    pub fn register(&mut self, name: &str, func: impl Fn(&mut NativeContext, Vec<Value>) -> NativeResult + 'static) {
        if self.builtins_ready {
            self.host_functions.push(name.to_string());
        }
        let function = Value::Function(Rc::new(Function::Native(NativeFunction { name: name.to_string(), params: Vec::new(), func: Box::new(func) })));
        self.add_builtin(name, function);
    }

    /// A value every script can use without `use`.
    fn add_builtin(&mut self, name: &str, function: Value) {
        // Replacing a built-in on purpose is allowed, so the host can override `outln`
        match self.host.builtin_names.get(name) {
            Some(&i) => self.host.builtins[i as usize] = function,
            None => {
                self.host.builtin_names.insert(name.to_string(), self.host.builtins.len() as u32);
                self.host.builtins.push(function);
            }
        }
    }

    /// Runs a script given as text. Variables and functions it declares are
    /// kept, so the next `run` can use them.
    pub fn run(&mut self, source: &str) -> Result<Outcome, Diagnostic> {
        self.errors.clear();
        self.warnings.clear();
        let path = self.host.state.script_path.clone();
        let (program, _) = crate::parse_in(source, 0, self.stack_budget, &self.host.loader, path.as_deref(), false)?;
        if self.check_types {
            self.check(&program).map_err(|d| self.locate(d))?;
        }
        let compiler = crate::compiler::Compiler::new(&self.globals, &self.host.builtin_names, self.stack_budget);
        let proto = compiler.script(&program).map_err(|d| self.locate(d))?;
        let mut interpreter = Interpreter::new(&mut self.host, self.stack_budget);
        let result = interpreter.run(proto, self.globals.clone());
        let _ = self.host.output.flush();
        let _ = self.host.error.flush();
        result.map_err(|d| self.locate(d))
    }

    /// Runs a line of the interactive prompt *(see Interactive in
    /// ideas/tooling/lks.md)*. Like `run`, what it declares stays for the next
    /// one, but declaring a name again at the top level replaces it, and a line that ends in an
    /// expression gives its value, which `$_` then holds. It's always checked.
    pub fn run_interactive(&mut self, source: &str) -> Result<(Outcome, Option<Shown>), Diagnostic> {
        self.errors.clear();
        self.warnings.clear();
        let path = self.host.state.script_path.clone();
        let source = with_semicolon(source);
        let parse = |s: &str| crate::parse_in(s, 0, self.stack_budget, &self.host.loader, path.as_deref(), false);
        let program = match parse(&source) {
            Ok((program, _)) => program,
            // `{'a' => 1}` is a map, not a block
            Err(e) => match source.trim_start().starts_with('{').then(|| parse(&format!("({});", source.trim_end().trim_end_matches(';')))) {
                Some(Ok((program, _))) => program,
                _ => return Err(e),
            },
        };
        let last = match program.last() {
            Some(crate::ast::Stmt { kind: crate::ast::StmtKind::Expr(_), span }) => Some(*span),
            _ => None,
        };
        // Back as it was if the line can't run
        let before = self.check_state.clone();
        self.keep_value = last;
        self.redeclare = true;
        let checked = self.check(&program);
        self.keep_value = None;
        self.redeclare = false;
        if let Err(e) = checked {
            self.check_state = before;
            return Err(self.locate(e));
        }
        let shown_ty = self.check_state.shown.take();
        self.globals.redeclare.set(true);
        let mut compiler = crate::compiler::Compiler::new(&self.globals, &self.host.builtin_names, self.stack_budget);
        if let (Some(span), Some(_)) = (last, &shown_ty) {
            compiler = compiler.keeping(span);
        }
        let proto = match compiler.script(&program) {
            Ok(proto) => proto,
            Err(e) => {
                self.check_state = before;
                return Err(self.locate(e));
            }
        };
        let mut interpreter = Interpreter::new(&mut self.host, self.stack_budget);
        let result = interpreter.run(proto, self.globals.clone());
        let shown = match (&result, shown_ty) {
            (Ok(Outcome::Finished), Some(ty)) => self.globals.get("$_").map(|value| Shown { value: self.shown(&value), ty }),
            _ => None,
        };
        let _ = self.host.output.flush();
        let _ = self.host.error.flush();
        result.map(|outcome| (outcome, shown)).map_err(|d| self.locate(d))
    }

    /// What can be written at `offset` *(in characters)* of a line of the
    /// prompt, with what the lines before it declared. Nothing is declared by
    /// asking.
    pub fn complete_interactive(&mut self, line: &str, offset: usize) -> crate::checker::complete::Completion {
        let before = self.check_state.clone();
        self.set_completion(None, offset);
        self.redeclare = true;
        let _ = self.check_source(line);
        self.redeclare = false;
        let found = self.completion().unwrap_or_default();
        self.completion = None;
        self.check_state = before;
        found
    }

    /// A value as the prompt shows it: like inside a list, with objects that
    /// implement `IPrintable` printed by their `toString()`.
    fn shown(&mut self, value: &crate::value::Value) -> String {
        struct Nested<'a>(&'a crate::value::Value);
        impl std::fmt::Display for Nested<'_> {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.write_nested(f)
            }
        }
        let mut interpreter = Interpreter::new(&mut self.host, self.stack_budget);
        let _printed = interpreter.printable(std::slice::from_ref(value), crate::token::Span::default()).ok();
        Nested(value).to_string()
    }

    /// The tokens of a script, one per line with its line and column, for
    /// debugging Lakescript itself *(`lks --tokens`)*.
    pub fn tokens(&self, source: &str) -> Result<String, Diagnostic> {
        let tokens = crate::lexer::tokenize(source)?;
        Ok(tokens.iter().map(|t| format!("{}:{}\t{:?}\n", t.span.line, t.span.column, t.kind)).collect())
    }

    /// The syntax tree of a script, one statement per line, for debugging
    /// Lakescript itself *(`lks --ast`)*. It changes between versions.
    pub fn syntax_tree(&self, source: &str) -> Result<String, Diagnostic> {
        let program = crate::parse_budgeted(source, 0, self.stack_budget)?;
        Ok(program.iter().map(|stmt| format!("{stmt}\n")).collect())
    }

    /// The bytecode a script compiles to, as text, without running it. It's
    /// for debugging Lakescript itself *(`lks --bytecode`)*: the bytecode
    /// changes between versions.
    pub fn bytecode(&mut self, source: &str) -> Result<String, Diagnostic> {
        let program = crate::parse_budgeted(source, 0, self.stack_budget)?;
        let globals = Globals::default();
        let compiler = crate::compiler::Compiler::new(&globals, &self.host.builtin_names, self.stack_budget);
        Ok(compiler.script(&program)?.listing())
    }

    /// Runs a script file. Its folder is where `use` looks first (the folder
    /// of the real file, if it's reached through a link), and
    /// `process::scriptPath()` returns it.
    pub fn run_file(&mut self, path: &Path) -> Result<Outcome, Diagnostic> {
        let source = self.open_file(path)?;
        self.run(&source)
    }

    /// Type checks a script without running it. Its folder is where `use`
    /// looks first, like with `run_file`, and the modules it uses are checked too.
    pub fn check_file(&mut self, path: &Path) -> Result<(), Diagnostic> {
        let source = self.open_file(path)?;
        self.check_source(&source)
    }

    /// Type checks a script given as text without running it.
    pub fn check_source(&mut self, source: &str) -> Result<(), Diagnostic> {
        self.found.clear();
        self.errors.clear();
        self.warnings.clear();
        if self.record_names {
            self.checked_source = source.to_string();
        }
        let path = self.host.state.script_path.clone();
        if !self.editing() {
            let (program, _) = crate::parse_in(source, 0, self.stack_budget, &self.host.loader, path.as_deref(), false)?;
            let result = self.check(&program).map_err(|d| self.locate(d));
            self.add_unused_imports(source, &program);
            return result;
        }
        // For an editor, the code is checked also after a syntax error, for its names
        let (program, syntax) = crate::parse_in(source, 0, self.stack_budget, &self.host.loader, path.as_deref(), true)?;
        let result = self.check(&program).map_err(|d| self.locate(d));
        self.add_unused_imports(source, &program);
        // Checked as a module, its syntax errors are already the module's
        if syntax.is_empty() || self.checked_as_module {
            return result;
        }
        // Every syntax error, then the type errors of what could be read. One
        // place gets one: after a missing `)`, the `;` is missing there too
        let first = syntax[0].clone();
        let types = std::mem::take(&mut self.errors);
        let mut places = std::collections::HashSet::new();
        let syntax: Vec<Diagnostic> = syntax.into_iter().filter(|d| places.insert((d.span.file, d.span.start))).map(|d| self.locate(d)).collect();
        self.errors = syntax.into_iter().chain(types).collect();
        Err(first)
    }

    /// The script's `use` lines that are never used, with the other warnings.
    fn add_unused_imports(&mut self, source: &str, program: &[crate::ast::Stmt]) {
        // Checked as a module, whose check found them
        if self.checked_as_module {
            return;
        }
        let unused = crate::unused_imports(source, 0, program);
        if !unused.is_empty() {
            let all = std::mem::take(&mut self.warnings).into_iter().chain(unused).collect();
            self.warnings = crate::checker::in_order(all);
        }
    }

    /// Whether the checks are for an editor: they go on after syntax errors.
    fn editing(&self) -> bool {
        self.record_names || self.completion.is_some()
    }

    /// Makes the checks find what can be written at a place: the names in
    /// scope there, and the members of the value before a `.` *(see
    /// `completion`)*. `file` is the file as errors name it, or `None` for
    /// the script being checked. `offset` counts characters.
    pub fn set_completion(&mut self, file: Option<String>, offset: usize) {
        self.completion = Some(crate::checker::complete::Request { file, offset, result: None });
    }

    /// What the last check found at the place given to `set_completion`.
    pub fn completion(&mut self) -> Option<crate::checker::complete::Completion> {
        self.completion.as_mut()?.result.take()
    }

    /// Makes the checks note what they find about each name: its type, where
    /// it's declared and its `///` comment, for editors. `names` gives them.
    /// It's off by default. A module already checked by this engine isn't
    /// checked again, so its names are only in the first check that uses it.
    pub fn set_names(&mut self, record: bool) {
        self.record_names = record;
    }

    /// The names the last check found, up to its first error, when `set_names` is on.
    pub fn names(&mut self) -> Vec<crate::checker::names::Name> {
        let found = std::mem::take(&mut self.found);
        let loader = &self.host.loader;
        let script = &self.checked_source;
        crate::checker::names::locate(found, |file| match file {
            None => Some(script.clone()),
            Some(path) => loader.read(Path::new(path)).ok(),
        })
    }

    /// Uses this text for a file instead of what's on the disk, for every
    /// later check or run: the file an editor has open, before it's saved.
    pub fn set_file_text(&mut self, path: &Path, text: impl Into<String>) {
        let real = crate::paths::canonical(path);
        self.host.loader.overlay.insert(real, text.into());
    }

    /// Type checks a script given as text, as if it were the file at `path`:
    /// its folder is where `use` looks first, like with `check_file`.
    pub fn check_text(&mut self, path: &Path, text: &str) -> Result<(), Diagnostic> {
        self.use_script_path(path);
        self.check_source(text)
    }

    /// Reads a script and makes its folder the first place `use` looks.
    pub(crate) fn open_file(&mut self, path: &Path) -> Result<String, Diagnostic> {
        let real = crate::paths::canonical(path);
        let source = self
            .host
            .loader
            .read(&real)
            .map_err(|e| Diagnostic::new(format!("can't read {}: {e}", path.display()), Default::default()))?;
        self.use_script_path(path);
        Ok(source)
    }

    fn use_script_path(&mut self, path: &Path) {
        let real = crate::paths::canonical(path);
        if let Some(folder) = real.parent()
            && !self.host.loader.roots.iter().any(|r| r == folder)
        {
            self.host.loader.roots.insert(0, folder.to_path_buf());
        }
        self.host.loader.files[0] = path.display().to_string();
        self.host.state.script_path = Some(real);
        self.host.state.script_name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    }

    /// The folder `std/resources` reads from, instead of `resources/` next to
    /// the script *(i.e. a project's own `resources/`, or `lks --resources`)*.
    pub fn set_resources(&mut self, folder: &Path) {
        self.host.state.resources = crate::host::Resources::Folder(folder.to_path_buf());
    }

    /// Runs a bundle, a `.lkb` made by `ferry bundle` *(see
    /// `ideas/tooling/bundles.md`)*: its command, with the modules and the
    /// resources inside it. `process::scriptPath()` gives the `.lkb`.
    #[cfg(feature = "bundle")]
    pub fn run_bundle(&mut self, path: &Path) -> Result<Outcome, Diagnostic> {
        let opened = crate::bundle::open(path).map_err(|m| Diagnostic::new(m, Default::default()))?;
        let file = crate::paths::canonical(path);
        // Its files are read from memory, at paths inside it *(i.e. `todo.lkb/src/...`)*
        for (name, bytes) in &opened.files {
            if name.ends_with(".lks") && (name.starts_with("bin/") || name.starts_with("src/")) {
                let text = String::from_utf8_lossy(bytes).into_owned();
                self.host.loader.overlay.insert(file.join(name), text);
            }
        }
        let script = file.join("bin").join(format!("{}.lks", opened.info.command));
        let source = self.host.loader.overlay.get(&script).cloned().unwrap_or_default();
        // Like a project: the folder of the script, then `src/`
        let src = file.join("src");
        if !self.host.loader.roots.contains(&src) {
            self.host.loader.roots.insert(0, src);
        }
        self.use_script_path(&script);
        self.host.state.script_path = Some(file.clone());
        self.host.state.script_name = path.file_name().map(|n| n.to_string_lossy().into_owned());
        self.host.state.resources = crate::host::Resources::Files(std::rc::Rc::new(opened.resources));
        self.run(&source)
    }

    /// The name of the command the script is run as, for the `Usage:` line
    /// of `--help` *(i.e. `cinder`, for `ferry run cinder`)*. Without it,
    /// it's the name of the script's path as it was given.
    pub fn set_command_name(&mut self, name: &str) {
        self.host.state.command_name = Some(name.to_string());
    }

    /// Checks a script. When what it uses loads the script itself as a
    /// module *(i.e. `store/Customer.lks`, whose `Order` uses `Customer`)*,
    /// it's checked again as that module, like `ferry check` does: as a
    /// script, its classes would be other types than the module's.
    fn check(&mut self, program: &[crate::ast::Stmt]) -> Result<(), Diagnostic> {
        self.checked_as_module = false;
        let result = self.check_once(program);
        let Some(script) = self.host.state.script_path.clone() else { return result };
        if !(self.check_cache.contains_key(&script) || self.check_declared.contains_key(&script)) {
            return result;
        }
        let Some(stem) = script.file_stem().and_then(|s| s.to_str()) else { return result };
        let Ok((module, _)) = crate::parse_in(&format!("use {stem} as _module;\n"), 0, self.stack_budget, &self.host.loader, Some(&script), false) else {
            return result;
        };
        self.check_cache.clear();
        self.check_classes.clear();
        self.check_declared.clear();
        self.found.clear();
        // What an editor wants is now in that module
        if let Some(request) = self.completion.as_mut()
            && request.file.is_none()
        {
            request.file = Some(script.display().to_string());
            request.result = None;
        }
        self.checked_as_module = true;
        // The script's file is named as it was given, not as the module's path
        let full = Some(script.display().to_string());
        let given = self.host.loader.files[0].clone();
        let rename = |mut d: Diagnostic| {
            if d.file == full {
                d.file = Some(given.clone());
            }
            d
        };
        let result = self.check_once(&module).map_err(rename);
        self.errors = std::mem::take(&mut self.errors).into_iter().map(rename).collect();
        self.warnings = std::mem::take(&mut self.warnings).into_iter().map(rename).collect();
        result
    }

    fn check_once(&mut self, program: &[crate::ast::Stmt]) -> Result<(), Diagnostic> {
        let mut module_errors = Vec::new();
        let mut module_warnings = Vec::new();
        let prelude = self.prelude.get_or_insert_with(crate::checker::prelude::Prelude::shared).clone();
        let recover = self.editing();
        let modules = crate::checker::Modules {
            loader: &self.host.loader,
            cache: &mut self.check_cache,
            checking: Vec::new(),
            classes: &mut self.check_classes,
            declared: &mut self.check_declared,
            declaring: Vec::new(),
            names: if self.record_names { Some(&mut self.found) } else { None },
            complete: self.completion.as_mut(),
            recover,
            errors: &mut module_errors,
            warnings: &mut module_warnings,
        };
        let mut checker = crate::checker::Checker::new(&prelude, modules, &mut self.check_state, &self.host_functions);
        checker.stack_budget = self.stack_budget;
        checker.keep_value = self.keep_value;
        checker.redeclare = self.redeclare;
        let (mut errors, mut warnings) = checker.check_program(program);
        warnings.extend(module_warnings);
        self.warnings = crate::checker::in_order(warnings).into_iter().map(|d| self.locate(d)).collect();
        // The rest of the errors of a module with one, after the first, which the script has
        if !errors.is_empty() {
            errors.extend(module_errors);
        }
        let errors: Vec<Diagnostic> = crate::checker::in_order(errors).into_iter().map(|d| self.locate(d)).collect();
        let first = errors.first().cloned();
        self.errors = errors;
        match first {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// The warnings of the last check, in the order of the code: names never
    /// used and code that never runs *(see Warnings in
    /// ideas/tooling/diagnostics.md)*, in the script and the modules it uses,
    /// but not in the standard library. They never make a check fail.
    pub fn warnings(&self) -> &[Diagnostic] {
        &self.warnings
    }

    /// Every error of the last check or run that failed on its types, in
    /// the order of the code: the checker goes on after one, so they're all
    /// there at once *(see Every error at once in ideas/tooling/lsp.md)*.
    /// The check itself gives the first one. Empty when the last one had
    /// none, or failed on something else *(a syntax error outside an editor,
    /// or while running)*. For an editor, the syntax errors come first.
    pub fn errors(&self) -> &[Diagnostic] {
        &self.errors
    }

    /// Fills in the file of an error that happened in a module.
    pub(crate) fn locate(&self, mut diagnostic: Diagnostic) -> Diagnostic {
        let file = diagnostic.span.file as usize;
        if file > 0 && diagnostic.file.is_none() {
            diagnostic.file = self.host.loader.files.get(file).cloned();
        }
        diagnostic
    }

    fn register_builtins(&mut self) {
        self.register("outln", |ctx, args| print(&mut *ctx.output, args, "outln", true));
        // What a failed `assert` calls *(see `assertion` in compiler.rs)*
        self.register("__assertFailed", |_, args| {
            let text = match args.first() {
                Some(Value::Str(s)) => s.to_string(),
                _ => String::new(),
            };
            // With a message, it comes first, and the condition under it
            let mut message = match args.get(1) {
                Some(Value::Null) | None => format!("assert failed: {text}"),
                Some(Value::Str(m)) => format!("assert failed: {m}\n  condition: {text}"),
                Some(other) => format!("assert failed: {}\n  condition: {text}", other.nested()),
            };
            if let [_, _, left, right] = args.as_slice() {
                // A value of several lines goes on under its first one, after the `'`
                let aligned = |v: &Value| v.nested().replace('\n', &format!("\n{}", " ".repeat(10)));
                message.push_str(&format!("\n  left:  {}\n  right: {}", aligned(left), aligned(right)));
                // `==` compares lists and maps by reference
                let what = match (left, right) {
                    (Value::List(_), Value::List(_)) => Some("lists"),
                    (Value::Map(_), Value::Map(_)) => Some("maps"),
                    _ => None,
                };
                if let Some(what) = what.filter(|_| left.equals(right) && !left.same(right)) {
                    message.push_str(&format!("\n  They're two {what} with the same values: `==` checks if they're the same {}, and `.equals()` compares their values", &what[..what.len() - 1]));
                }
            }
            Err(NativeError::new(crate::exceptions::ASSERTION_ERROR, message))
        });
        self.register("out", |ctx, args| print(&mut *ctx.output, args, "out", false));
        self.register("errln", |ctx, args| print(&mut *ctx.error, args, "errln", true));
        self.register("err", |ctx, args| print(&mut *ctx.error, args, "err", false));
        self.register("exit", |ctx, args| {
            let code = match args.as_slice() {
                [] => 0,
                [v] => match v.as_whole() {
                    Some(n) if (0..=255).contains(&n) => n as i32,
                    _ => return Err(NativeError::new("TypeError", "`exit` takes a whole number from 0 to 255")),
                },
                _ => return Err(NativeError::new("TypeError", "`exit` takes one exit code")),
            };
            if !ctx.exit_allowed {
                return Err("`exit` isn't allowed here".into());
            }
            ctx.exit = Some(code);
            Ok(Value::Null)
        });
        for (name, method, spec) in crate::operators::INTERFACES {
            let class = crate::value::Class {
                name: Rc::from(*name),
                interface: true,
                exception: None,
                is_enum: false,
                values: std::cell::RefCell::new(Vec::new()),
                parent: None,
                interfaces: Vec::new(),
                // A static method is checked before the script runs, not when a class is made
                required: if spec.is_static { Vec::new() } else { vec![Rc::from(*method)] },
                fields: Vec::new(),
                methods: HashMap::new(),
                method_list: Vec::new(),
                operators: Vec::new(),
                statics: std::cell::RefCell::new(indexmap::IndexMap::new()),
                constructor: None,
                init: None,
                defaults: Vec::new(),
                command: None,
            };
            self.add_builtin(name, Value::Class(Rc::new(class)));
        }
        for (name, _) in crate::exceptions::TREE {
            self.register(name, move |_, args| match args.as_slice() {
                [] => Ok(Value::Exception(crate::exceptions::new(name, "", Default::default()))),
                [Value::Str(message)] => Ok(Value::Exception(crate::exceptions::new(name, &**message, Default::default()))),
                _ => Err(format!("`{name}` takes one message string").into()),
            });
        }
    }
}

fn print(to: &mut dyn Write, args: Vec<Value>, name: &str, newline: bool) -> NativeResult {
    // Written straight into the output, without making a string of it first
    let end = if newline { "\n" } else { "" };
    let result = match args.as_slice() {
        [] => write!(to, "{end}"),
        [Value::Str(text)] => write!(to, "{text}{end}"),
        [value] => write!(to, "{value}{end}"),
        _ => {
            return Err(NativeError::new(
                "TypeError",
                format!("`{name}` takes one value. Use an f-string to print several (i.e. f\"{{$a}} {{$b}}\")"),
            ));
        }
    };
    result.map_err(|e| NativeError::new("IOError", format!("can't write the output: {e}")))?;
    Ok(Value::Null)
}

/// Output kept in memory, to read what a script printed. Clones share the
/// same buffer.
#[derive(Clone, Default)]
pub struct CapturedOutput(Rc<RefCell<Vec<u8>>>);

impl CapturedOutput {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.borrow()).into_owned()
    }
}

impl Write for CapturedOutput {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A line typed at the prompt or given to `lks -e`, with the `;` its last
/// statement can leave out *(i.e. `outln(1.5.round())`)*: one is added when it
/// doesn't end in `;` or `}`.
pub fn with_semicolon(source: &str) -> String {
    use crate::token::TokenKind;
    let Ok(tokens) = crate::lexer::tokenize(source) else { return source.to_string() };
    match tokens.iter().rev().find(|t| t.kind != TokenKind::Eof).map(|t| &t.kind) {
        None | Some(TokenKind::Semicolon | TokenKind::RBrace) => source.to_string(),
        Some(_) => format!("{};", source.trim_end()),
    }
}

/// Whether code typed at the prompt isn't finished, so the prompt asks for
/// another line: a `(`, `[` or `{` not closed yet, or a string or a comment
/// that goes on *(see Interactive in ideas/tooling/lks.md)*.
pub fn unfinished(source: &str) -> bool {
    use crate::token::TokenKind;
    match crate::lexer::tokenize(source) {
        Err(e) => {
            // Only a string of several lines, `"""`, goes on to the next line: one with `'` or `"` is an error
            let rest: String = source.chars().skip(e.span.start).take(4).collect();
            match e.message.as_str() {
                m if m.starts_with("this string is never closed") => rest.trim_start_matches(['f', '%', 'x']).starts_with("\"\"\"") && !m.contains("several lines"),
                m => m.contains("never closed"),
            }
        }
        Ok(tokens) => {
            let mut depth = 0i32;
            for t in &tokens {
                match t.kind {
                    TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace | TokenKind::QuestionBracket => depth += 1,
                    TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth -= 1,
                    _ => {}
                }
            }
            depth > 0
        }
    }
}
