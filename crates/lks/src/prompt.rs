//! The interactive `lks`, like Ruby's irb *(see Interactive in
//! ideas/tooling/lks.md)*: each line runs as it's entered, what it declares
//! stays, and a line that gives a value shows it with its type.

use std::borrow::Cow;
use std::cell::RefCell;
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use lakescript::highlight::{self, Style};
use lakescript::terminal::Paint;
use lakescript::{Diagnostic, Engine, Outcome, Shown};
use reedline::{
    ColumnarMenu, Completer, CompletionResult, Emacs, FileBackedHistory, Highlighter, KeyCode, KeyModifiers, MenuBuilder, Prompt, PromptEditMode,
    PromptHistorySearch, Reedline, ReedlineEvent, ReedlineMenu, Signal, Span, StyledText, Suggestion, ValidationResult, Validator,
    default_emacs_keybindings,
};

/// How errors name the code typed at the prompt.
const NAME: &str = "input";

thread_local! {
    /// The prompt's engine. Here, and not in the completer, since reedline
    /// wants a completer it can send to another thread, and an engine can't
    /// be: reedline asks for completions on the thread that reads the line.
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
}

fn with_engine<T>(f: impl FnOnce(&mut Engine) -> T) -> T {
    ENGINE.with(|e| f(e.borrow_mut().as_mut().expect("the prompt has its engine")))
}

/// Opens the prompt. On a terminal, with a line editor, colors, completion
/// and history; otherwise it reads the lines of stdin with the same rules,
/// without showing a prompt.
pub fn run(engine: Engine, out: Paint, err: Paint) -> ExitCode {
    ENGINE.with(|e| *e.borrow_mut() = Some(engine));
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        interactive(out, err)
    } else {
        plain(out, err)
    }
}

/// What the prompt does with an entry: shows its value or its error. `Some`
/// with the exit code when it called `exit()`.
fn enter(code: &str, out: Paint, err: Paint) -> Option<ExitCode> {
    if code.trim().is_empty() {
        return None;
    }
    match with_engine(|e| e.run_interactive(code)) {
        Ok((Outcome::Exit(status), _)) => return Some(ExitCode::from(status.clamp(0, 255) as u8)),
        Ok((Outcome::Finished, Some(shown))) => println!("{}", show_value(&shown, out)),
        Ok((Outcome::Finished, None)) => {}
        Err(diagnostic) => {
            let all = with_engine(|e| if e.errors().is_empty() { vec![diagnostic.clone()] } else { e.errors().to_vec() });
            let shown: Vec<String> = all.iter().map(|d| show_error(d, code, err)).collect();
            eprintln!("{}", shown.join("\n\n"));
        }
    }
    let _ = std::io::stdout().flush();
    None
}

/// `[1, 2] : list<number>`, with the value colored like code.
fn show_value(shown: &Shown, out: Paint) -> String {
    if out.0 {
        format!("{} \x1b[90m:\x1b[0m \x1b[36m{}\x1b[0m", highlight::ansi(&shown.value), shown.ty)
    } else {
        format!("{} : {}", shown.value, shown.ty)
    }
}

/// An error with the code it points to: the entry, or the module it's in.
fn show_error(diagnostic: &Diagnostic, code: &str, paint: Paint) -> String {
    match diagnostic.file.as_deref().and_then(|f| std::fs::read_to_string(f).ok()) {
        Some(source) => diagnostic.render_with_source_painted(NAME, &source, paint),
        None if diagnostic.span.line > 0 => diagnostic.render_with_source_painted(NAME, code, paint),
        None => diagnostic.render_painted(NAME, paint),
    }
}

/// stdin isn't a terminal: its lines, an entry once it's finished.
fn plain(out: Paint, err: Paint) -> ExitCode {
    let mut entry = String::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        entry.push_str(&line);
        entry.push('\n');
        if lakescript::unfinished(&entry) {
            continue;
        }
        if let Some(code) = enter(&std::mem::take(&mut entry), out, err) {
            return code;
        }
    }
    match enter(&entry, out, err) {
        Some(code) => code,
        None => ExitCode::SUCCESS,
    }
}

fn interactive(out: Paint, err: Paint) -> ExitCode {
    let mut keys = default_emacs_keybindings();
    keys.add_binding(
        KeyModifiers::NONE,
        KeyCode::Tab,
        ReedlineEvent::UntilFound(vec![ReedlineEvent::Menu("completion".into()), ReedlineEvent::MenuNext]),
    );
    let menu = ColumnarMenu::default().with_name("completion");
    let mut editor = Reedline::create()
        .with_edit_mode(Box::new(Emacs::new(keys)))
        .with_validator(Box::new(Unfinished))
        .with_completer(Box::new(Names))
        .with_menu(ReedlineMenu::EngineCompleter(Box::new(menu)));
    if out.0 {
        editor = editor.with_highlighter(Box::new(Colors));
    }
    if let Some(file) = history_file()
        && let Ok(history) = FileBackedHistory::with_file(1000, file)
    {
        editor = editor.with_history(Box::new(history));
    }
    println!("Lakescript {}. Ctrl+D or exit() to leave.", env!("CARGO_PKG_VERSION"));
    loop {
        match editor.read_line(&LksPrompt) {
            Ok(Signal::Success(code)) => {
                if let Some(status) = enter(&code, out, err) {
                    return status;
                }
            }
            // Ctrl+C clears the line, like in a shell
            Ok(Signal::CtrlC(_)) => {}
            Ok(Signal::CtrlD) => return ExitCode::SUCCESS,
            Ok(_) => {}
            Err(e) => {
                eprintln!("lks: the prompt stopped: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
}

/// Where the history is kept between sessions: the state folder of `lks`,
/// like `dirs::App('lks').state()` gives *(see ideas/stdlib/dirs.md)*.
fn history_file() -> Option<PathBuf> {
    let folder = if cfg!(windows) {
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("lks").join("state")
    } else {
        let base = match std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
            Some(base) => PathBuf::from(base),
            None => PathBuf::from(std::env::var_os("HOME")?).join(".local").join("state"),
        };
        base.join("lks")
    };
    std::fs::create_dir_all(&folder).ok()?;
    Some(folder.join("history"))
}

struct LksPrompt;

impl Prompt for LksPrompt {
    fn render_prompt_left(&self) -> Cow<'_, str> {
        Cow::Borrowed("lks")
    }

    fn render_prompt_right(&self) -> Cow<'_, str> {
        Cow::Borrowed("")
    }

    fn render_prompt_indicator(&self, _: PromptEditMode) -> Cow<'_, str> {
        Cow::Borrowed("> ")
    }

    fn render_prompt_multiline_indicator(&self) -> Cow<'_, str> {
        Cow::Borrowed("...> ")
    }

    fn render_prompt_history_search_indicator(&self, search: PromptHistorySearch) -> Cow<'_, str> {
        Cow::Owned(format!("(search: {}) ", search.term))
    }
}

/// The colors of `lakescript::highlight`, as reedline wants them.
struct Colors;

impl Highlighter for Colors {
    fn highlight(&self, line: &str, _cursor: usize) -> StyledText {
        use reedline::Color;
        let mut text = StyledText::new();
        for (range, style) in highlight::pieces(line) {
            let paint = match style {
                Style::Plain => nu_ansi_term::Style::new(),
                Style::Keyword => Color::Purple.normal(),
                Style::Type | Style::Module => Color::Cyan.normal(),
                Style::Variable => Color::Yellow.normal(),
                Style::Function => Color::Blue.normal(),
                Style::String => Color::Green.normal(),
                Style::Literal => Color::Red.normal(),
                Style::Comment => Color::DarkGray.normal(),
            };
            text.push((paint, line[range].to_string()));
        }
        text
    }
}

/// Enter asks for another line while the code isn't finished.
struct Unfinished;

impl Validator for Unfinished {
    fn validate(&self, line: &str) -> ValidationResult {
        if lakescript::unfinished(line) { ValidationResult::Incomplete } else { ValidationResult::Complete }
    }
}

/// Completion from the checker, like in the editor: what fits before the cursor.
struct Names;

const KEYWORDS: &[&str] = &[
    "let", "const", "if", "else", "for", "in", "while", "switch", "case", "default", "break", "continue", "return", "yield", "try", "catch", "finally", "throw",
    "assert", "unimplemented", "true", "false", "null", "use", "pub", "class", "interface", "enum", "command", "static", "new", "override", "implement",
    "extends", "any", "void", "never", "bool", "number", "string", "bytes", "regex", "range", "list", "map", "result",
];

impl Completer for Names {
    fn complete(&mut self, line: &str, pos: usize) -> CompletionResult {
        CompletionResult::fresh(suggestions(line, pos))
    }
}

/// What can be written at byte `pos` of the entry.
pub fn suggestions(line: &str, pos: usize) -> Vec<Suggestion> {
    let before: Vec<char> = line[..pos].chars().collect();
    let cursor = before.len();
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '?';
    let mut start = cursor;
    while start > 0 && word(before[start - 1]) {
        start -= 1;
    }
    let typed: String = before[start..].iter().collect();
    enum Context {
        Member,
        Variable,
        Own,
        Path(String),
        Word,
    }
    let context = match start.checked_sub(1).map(|i| before[i]) {
        Some('.') if start >= 2 && before[start - 2] == '.' => return Vec::new(),
        Some('.') => Context::Member,
        Some('$') => Context::Variable,
        Some('@') => Context::Own,
        Some(':') if start >= 2 && before[start - 2] == ':' => {
            let mut s = start - 2;
            while s > 0 && word(before[s - 1]) {
                s -= 1;
            }
            Context::Path(before[s..start - 2].iter().collect())
        }
        _ => Context::Word,
    };
    // A `$` alone isn't a variable yet: it gets a name, so the line can be read
    let mut text = line.to_string();
    if matches!(context, Context::Variable) && typed.is_empty() {
        text.insert_str(pos, "lksCompleting");
    }
    let found = with_engine(|e| e.complete_interactive(&text, cursor));
    let byte = |chars: usize| before[..chars].iter().map(|c| c.len_utf8()).sum::<usize>();
    // The `$` is replaced too
    let from = if matches!(context, Context::Variable) { byte(start - 1) } else { byte(start) };
    let items: Vec<(String, String)> = match context {
        Context::Member => found.members.unwrap_or_default().into_iter().map(|i| (i.label, i.detail)).collect(),
        Context::Own => found.own.into_iter().map(|i| (i.label, i.detail)).collect(),
        Context::Path(name) => found.paths.get(&name).cloned().unwrap_or_default().into_iter().map(|i| (i.label, i.detail)).collect(),
        Context::Variable => found.scope.into_iter().filter(|i| i.label.starts_with('$')).map(|i| (i.label, i.detail)).collect(),
        Context::Word => found
            .scope
            .into_iter()
            .map(|i| (i.label, i.detail))
            .chain(KEYWORDS.iter().map(|k| (k.to_string(), String::new())))
            .collect(),
    };
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Suggestion> = items
        .into_iter()
        .filter(|(label, _)| label.trim_start_matches('$').starts_with(&typed) && seen.insert(label.clone()))
        .map(|(label, detail)| Suggestion {
            value: label,
            description: (!detail.is_empty()).then_some(detail),
            span: Span { start: from, end: pos },
            ..Default::default()
        })
        .collect();
    out.sort_by(|a, b| a.value.trim_start_matches('$').cmp(b.value.trim_start_matches('$')));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(line: &str) -> Vec<String> {
        suggestions(line, line.len()).into_iter().map(|s| s.value).collect()
    }

    /// Completion knows what the lines before declared, with their types.
    #[test]
    fn completes_what_was_declared() {
        ENGINE.with(|e| *e.borrow_mut() = Some(Engine::with_output(lakescript::CapturedOutput::new())));
        with_engine(|e| e.run_interactive("use std/time; let $words = ['a']; number twice(number $n) = $n * 2;")).unwrap();
        let members = labels("$words.");
        assert!(members.contains(&"push".to_string()) && members.contains(&"map".to_string()), "{members:?}");
        assert_eq!(labels("$wo"), ["$words"]);
        assert_eq!(labels("tw"), ["twice"]);
        assert!(labels("time::").contains(&"now".to_string()));
        assert!(labels("$words.first()!.up").contains(&"upper".to_string()));
        // The `$` is replaced with the whole name
        let s = suggestions("outln($w", 8);
        assert_eq!((s[0].span.start, s[0].span.end), (6, 8));
        // Asking declares nothing
        with_engine(|e| e.run_interactive("let $words = 1;")).unwrap();
        assert!(labels("$words.").contains(&"round".to_string()));
    }
}
