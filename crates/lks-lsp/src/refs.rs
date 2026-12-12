//! The outline of a file, find references and rename *(see ideas/tooling/lsp.md)*.
//!
//! References are the names the checker records whose definition is the same
//! place, in every file of the project: the open ones from their last check,
//! the others checked when asked.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use lakescript::Name;
use lakescript::outline::{Symbol, SymbolKind as Kind};
use lsp_types::{
    DocumentChangeOperation, DocumentChanges, DocumentSymbol, DocumentSymbolResponse, Location, OneOf, OptionalVersionedTextDocumentIdentifier, PrepareRenameResponse, Range, RenameFile,
    ResourceOp, SymbolKind, TextDocumentEdit, TextDocumentPositionParams, TextEdit, Uri, WorkspaceEdit,
};

use crate::{Server, path_to_uri, position, uri_to_path};

/// How many files are looked in at most, for a script in a big folder.
const MAX_FILES: usize = 2000;

/// What a name is the name of: where its declaration writes it.
struct Target {
    file: PathBuf,
    start: usize,
    end: usize,
    /// As the declaration writes it *(i.e. `$count`, `@name`, `Person`)*.
    name: String,
    /// The type of a type module *(i.e. `Person` in `people/Person.lks`)*: the
    /// `use` lines of its file name it too.
    type_module: bool,
    /// A module, whose declaration is its file *(i.e. `util` in `use app/util;`)*.
    module: bool,
}

/// A place where a name is written, in characters.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Spot {
    file: PathBuf,
    start: usize,
    end: usize,
}

/// The `.lks` files a name can be used in: the project's, or, for a script
/// outside a project, the ones in its folder and the folders in it.
fn files(path: &Path) -> Vec<PathBuf> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let root = match ferry::project::Project::find(folder) {
        Ok(project) => project.dir,
        Err(_) => folder.to_path_buf(),
    };
    let mut out = Vec::new();
    walk(&lakescript::canonical(&root), 0, &mut out);
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if out.len() >= MAX_FILES {
            return;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        if path.is_dir() {
            if depth < 12 {
                walk(&path, depth + 1, out);
            }
        } else if path.extension().is_some_and(|e| e == "lks") {
            out.push(path);
        }
    }
}

/// The `$` or `@` a name starts with, and the rest.
fn split_sigil(written: &str) -> (&str, &str) {
    let rest = written.trim_start_matches(['$', '@']);
    (&written[..written.len() - rest.len()], rest)
}

fn slice(text: &str, start: usize, end: usize) -> String {
    text.chars().skip(start).take(end.saturating_sub(start)).collect()
}

impl Server {
    /// What the name under the cursor is the name of.
    fn target(&self, at: &TextDocumentPositionParams) -> Result<Target, String> {
        let (name, text) = self.name_at(at).ok_or("there's no name here")?;
        let written = slice(&text, name.start, name.end);
        let d = name.definition.as_ref().ok_or_else(|| format!("`{written}` is built into Lakescript"))?;
        let file = lakescript::canonical(Path::new(d.file.as_deref().ok_or_else(|| format!("`{written}` is built into Lakescript"))?));
        let source = self.text_of(&file).ok_or_else(|| format!("`{}` can't be read", file.display()))?;
        let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let class = lakescript::outline::outline(&source)
            .into_iter()
            .find(|s| s.name == stem && matches!(s.kind, Kind::Class | Kind::Interface | Kind::Enum | Kind::Command));
        if d.start == d.end {
            // A module: for a type module, its type
            return Ok(match class {
                Some(c) => Target { file, start: c.name_start, end: c.name_end, name: stem, type_module: true, module: false },
                None => Target { file, start: 0, end: 0, name: stem, type_module: false, module: true },
            });
        }
        let type_module = class.is_some_and(|c| c.name_start == d.start);
        Ok(Target { name: slice(&source, d.start, d.end), file, start: d.start, end: d.end, type_module, module: false })
    }

    /// The names of a file: from its last check if it's open, or checked now.
    fn names_in(&self, file: &Path) -> Vec<Name> {
        let open = self.names.iter().find(|(path, _)| lakescript::canonical(path) == file);
        match open {
            Some((_, names)) => names.clone(),
            None => self.check(file).2,
        }
    }

    /// The path the editor knows a file by: the one it opened it with.
    fn editor_path(&self, file: &Path) -> PathBuf {
        self.documents.keys().find(|p| lakescript::canonical(p) == file).cloned().unwrap_or_else(|| file.to_path_buf())
    }

    fn uri_for(&self, file: &Path) -> Option<Uri> {
        path_to_uri(&self.editor_path(file))
    }

    /// Every place the target's name is written, its declaration too.
    fn spots(&self, from: &Path, target: &Target) -> Vec<Spot> {
        let mut files = files(from);
        for open in self.documents.keys().filter(|p| p.extension().is_some_and(|e| e == "lks")) {
            let open = lakescript::canonical(open);
            if !files.contains(&open) {
                files.push(open);
            }
        }
        let mut out = Vec::new();
        for file in &files {
            for name in self.names_in(file) {
                let Some(d) = &name.definition else { continue };
                let Some(def_file) = &d.file else { continue };
                let same = (d.start, d.end) == (target.start, target.end) && !target.module;
                // A `use` line names the file of a module
                let its_file = d.start == 0 && d.end == 0 && (target.type_module || target.module);
                if (same || its_file) && lakescript::canonical(Path::new(def_file)) == target.file {
                    out.push(Spot { file: file.clone(), start: name.start, end: name.end });
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    pub(crate) fn references(&self, at: &TextDocumentPositionParams, declaration: bool) -> Option<Vec<Location>> {
        let path = uri_to_path(&at.text_document.uri)?;
        let target = self.target(at).ok()?;
        let mut found = Vec::new();
        for spot in self.spots(&path, &target) {
            if !declaration && spot.file == target.file && (spot.start, spot.end) == (target.start, target.end) {
                continue;
            }
            let Some(text) = self.text_of(&self.editor_path(&spot.file)) else { continue };
            let range = Range { start: position(&text, spot.start), end: position(&text, spot.end) };
            found.push(Location { uri: self.uri_for(&spot.file)?, range });
        }
        Some(found)
    }

    /// The part of the name under the cursor that rename changes, without its `$` or `@`.
    pub(crate) fn prepare_rename(&self, at: &TextDocumentPositionParams) -> Result<PrepareRenameResponse, String> {
        self.renamable(at)?;
        let (name, text) = self.name_at(at).ok_or("there's no name here")?;
        let written = slice(&text, name.start, name.end);
        let (sigil, rest) = split_sigil(&written);
        let start = name.start + sigil.chars().count();
        let range = Range { start: position(&text, start), end: position(&text, name.end) };
        Ok(PrepareRenameResponse::RangeWithPlaceholder { range, placeholder: rest.to_string() })
    }

    /// The target, if it can be renamed from here.
    fn renamable(&self, at: &TextDocumentPositionParams) -> Result<Target, String> {
        let path = uri_to_path(&at.text_document.uri).ok_or("there's no name here")?;
        let target = self.target(at)?;
        if target.module {
            return Err(format!("`{}` is a module: rename its file", target.name));
        }
        if !files(&path).contains(&target.file) {
            return Err(format!("`{}` is declared in {}, outside this project", target.name, target.file.display()));
        }
        let (name, text) = self.name_at(at).ok_or("there's no name here")?;
        let written = slice(&text, name.start, name.end);
        if split_sigil(&written).1 != split_sigil(&target.name).1 {
            return Err(format!("`{written}` is another name for `{}`, given with `as`: rename it there", target.name));
        }
        Ok(target)
    }

    pub(crate) fn rename(&self, at: &TextDocumentPositionParams, new_name: &str) -> Result<WorkspaceEdit, String> {
        let path = uri_to_path(&at.text_document.uri).ok_or("there's no name here")?;
        let target = self.renamable(at)?;
        let (sigil, old) = split_sigil(&target.name);
        let new = new_name.trim().trim_start_matches(['$', '@']);
        valid_name(new, !sigil.is_empty())?;
        if new == old {
            return Ok(WorkspaceEdit::default());
        }
        // Only where it's written with its name: not where `as` gave it another
        let mut edits: BTreeMap<PathBuf, Vec<(usize, usize)>> = BTreeMap::new();
        for spot in self.spots(&path, &target) {
            let Some(text) = self.text_of(&self.editor_path(&spot.file)) else { continue };
            let written = slice(&text, spot.start, spot.end);
            let (lead, rest) = split_sigil(&written);
            if rest == old {
                edits.entry(spot.file).or_default().push((spot.start + lead.chars().count(), spot.end));
            }
        }
        // The file of a type module is named like its type
        let moved = match target.type_module {
            true => {
                let to = target.file.with_file_name(format!("{new}.lks"));
                let case_only = new.eq_ignore_ascii_case(old);
                if to.exists() && !case_only {
                    return Err(format!("`{}` already exists", to.display()));
                }
                Some((target.file.clone(), to, case_only))
            }
            false => None,
        };
        if !moved.as_ref().is_some_and(|m| m.2) {
            self.still_works(&path, &edits, moved.as_ref().map(|(from, to, _)| (from.as_path(), to.as_path())), old, new)?;
        }
        let mut operations = Vec::new();
        for (file, spans) in &edits {
            let text = self.text_of(&self.editor_path(file)).unwrap_or_default();
            let uri = self.uri_for(file).ok_or("a file has no URI")?;
            let list = spans
                .iter()
                .map(|(s, e)| OneOf::Left(TextEdit { range: Range { start: position(&text, *s), end: position(&text, *e) }, new_text: new.to_string() }))
                .collect();
            operations.push(DocumentChangeOperation::Edit(TextDocumentEdit { text_document: OptionalVersionedTextDocumentIdentifier { uri, version: None }, edits: list }));
        }
        if let Some((from, to, _)) = moved {
            let rename = RenameFile { old_uri: self.uri_for(&from).ok_or("a file has no URI")?, new_uri: path_to_uri(&to).ok_or("a file has no URI")?, options: None, annotation_id: None };
            operations.push(DocumentChangeOperation::Op(ResourceOp::Rename(rename)));
        }
        Ok(WorkspaceEdit { document_changes: Some(DocumentChanges::Operations(operations)), ..Default::default() })
    }

    /// Checks the project with the rename done: a file that had no error must
    /// still have none, or the rename would change what the code means.
    fn still_works(&self, from: &Path, edits: &BTreeMap<PathBuf, Vec<(usize, usize)>>, moved: Option<(&Path, &Path)>, old: &str, new: &str) -> Result<(), String> {
        let mut after = Server::default();
        for (path, text) in &self.documents {
            after.documents.insert(lakescript::canonical(path), text.clone());
        }
        for (file, spans) in edits {
            let text = self.text_of(&self.editor_path(file)).unwrap_or_default();
            after.documents.insert(file.clone(), replaced(&text, spans, new));
        }
        let mut files = files(from);
        if let Some((from, to)) = moved {
            let text = after.documents.remove(from).or_else(|| self.text_of(from)).unwrap_or_default();
            after.documents.insert(to.to_path_buf(), text);
            // The old file is gone: nothing may still use it
            after.documents.insert(from.to_path_buf(), String::new());
            files.retain(|f| f != from);
            files.push(to.to_path_buf());
        }
        for file in files {
            let before_file = match moved {
                Some((from, to)) if file == to => from.to_path_buf(),
                _ => file.clone(),
            };
            if !self.check(&before_file).0.is_empty() {
                continue;
            }
            if let Some(error) = after.check(&file).0.into_iter().next() {
                let place = error.file.clone().unwrap_or_else(|| file.display().to_string());
                return Err(format!("renaming `{old}` to `{new}` would break {place}:{}: {}", error.span.line, error.message));
            }
        }
        Ok(())
    }

    pub(crate) fn outline(&self, uri: &Uri) -> Option<DocumentSymbolResponse> {
        let path = uri_to_path(uri)?;
        let text = self.text_of(&path)?;
        let symbols = lakescript::outline::outline(&text);
        Some(DocumentSymbolResponse::Nested(symbols.iter().map(|s| document_symbol(s, &text)).collect()))
    }
}

/// `text` with the parts at `spans` *(in characters)* replaced by `new`.
fn replaced(text: &str, spans: &[(usize, usize)], new: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    let mut spans = spans.to_vec();
    spans.sort();
    for (start, end) in spans {
        out.extend(&chars[at..start]);
        out.push_str(new);
        at = end;
    }
    out.extend(&chars[at..]);
    out
}

/// Whether `new` can be the name: of a variable or field when `variable`.
fn valid_name(new: &str, variable: bool) -> Result<(), String> {
    let word = new.trim_end_matches('?');
    let shaped = !word.is_empty() && !word.starts_with(|c: char| c.is_ascii_digit()) && word.chars().all(|c| c.is_alphanumeric() || c == '_') && new.len() - word.len() <= 1;
    let code = if variable { format!("let ${new} = 1;") } else { format!("void {new}() {{}}") };
    if shaped && lakescript::parse(&code).is_ok() { Ok(()) } else { Err(format!("`{new}` can't be a name here")) }
}

#[allow(deprecated)]
fn document_symbol(symbol: &Symbol, text: &str) -> DocumentSymbol {
    let kind = match symbol.kind {
        Kind::Function => SymbolKind::FUNCTION,
        Kind::Class | Kind::Command => SymbolKind::CLASS,
        Kind::Interface => SymbolKind::INTERFACE,
        Kind::Enum => SymbolKind::ENUM,
        Kind::Constant => SymbolKind::CONSTANT,
        Kind::Variable => SymbolKind::VARIABLE,
        Kind::Field => SymbolKind::FIELD,
        Kind::Method => SymbolKind::METHOD,
        Kind::Constructor => SymbolKind::CONSTRUCTOR,
        Kind::EnumValue => SymbolKind::ENUM_MEMBER,
    };
    let detail = match symbol.kind {
        Kind::Command => Some("command".to_string()),
        _ => None,
    };
    let children: Vec<DocumentSymbol> = symbol.children.iter().map(|c| document_symbol(c, text)).collect();
    DocumentSymbol {
        name: symbol.name.clone(),
        detail,
        kind,
        tags: None,
        deprecated: None,
        range: Range { start: position(text, symbol.start), end: position(text, symbol.end) },
        selection_range: Range { start: position(text, symbol.name_start), end: position(text, symbol.name_end) },
        children: (!children.is_empty()).then_some(children),
    }
}
