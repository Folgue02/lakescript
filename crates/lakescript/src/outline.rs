//! The outline of a file, for editors: what it declares, with the members of
//! its classes inside them *(see Outline in ideas/tooling/lsp.md)*. It reads
//! code that's half written, as the editor's check does.

use crate::ast::{ClassDecl, ClassKind, MemberKind, Stmt, StmtKind};
use crate::token::Span;

/// What a declaration is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    Function,
    Class,
    Interface,
    Enum,
    Command,
    /// `const` at the top level.
    Constant,
    /// `let` at the top level.
    Variable,
    Field,
    Method,
    Constructor,
    EnumValue,
}

/// A declaration of the file, in characters: the whole of it, and its name.
#[derive(Debug, Clone, PartialEq)]
pub struct Symbol {
    /// As it's written *(i.e. `$count`, `@name`, `greet`, `Point`)*.
    pub name: String,
    pub kind: SymbolKind,
    pub start: usize,
    pub end: usize,
    pub name_start: usize,
    pub name_end: usize,
    /// The members of a class, the values of an enum, the subcommands of a command.
    pub children: Vec<Symbol>,
}

/// The declarations of a file, in order. Nothing when it can't be read at all.
pub fn outline(source: &str) -> Vec<Symbol> {
    let Ok(tokens) = crate::lexer::tokenize(source) else { return Vec::new() };
    let (program, _) = crate::parser::parse_recovering(tokens, crate::stack::DEFAULT_BUDGET);
    let chars: Vec<char> = source.chars().collect();
    let mut out = Vec::new();
    for stmt in &program {
        statement(stmt, &chars, &mut out);
    }
    out
}

fn statement(stmt: &Stmt, chars: &[char], out: &mut Vec<Symbol>) {
    match &stmt.kind {
        StmtKind::Pub(inner) => {
            // The whole statement, with its `pub`
            let before = out.len();
            statement(inner, chars, out);
            for s in &mut out[before..] {
                s.start = s.start.min(stmt.span.start);
            }
        }
        StmtKind::Function(decl) => out.extend(symbol(&decl.name, SymbolKind::Function, stmt.span, chars)),
        StmtKind::Class(decl) => out.extend(class(decl, stmt.span, chars)),
        StmtKind::Let { constant, name, .. } => {
            let kind = if *constant { SymbolKind::Constant } else { SymbolKind::Variable };
            out.extend(symbol(&format!("${name}"), kind, stmt.span, chars));
        }
        StmtKind::LetList { constant, names, rest, .. } => {
            let kind = if *constant { SymbolKind::Constant } else { SymbolKind::Variable };
            for name in names.iter().chain(rest) {
                out.extend(symbol(&format!("${name}"), kind, stmt.span, chars));
            }
        }
        _ => {}
    }
}

fn class(decl: &ClassDecl, span: Span, chars: &[char]) -> Option<Symbol> {
    let kind = match decl.kind {
        ClassKind::Class => SymbolKind::Class,
        ClassKind::Interface => SymbolKind::Interface,
        ClassKind::Enum => SymbolKind::Enum,
        ClassKind::Command => SymbolKind::Command,
    };
    // A subcommand's name is kept with its command's *(`Tool::Add`)*: only its own is written
    let own = decl.name.rsplit("::").next().unwrap_or(&decl.name);
    let mut found = symbol(own, kind, span, chars)?;
    for value in &decl.values {
        found.children.extend(symbol(&value.name, SymbolKind::EnumValue, value.span, chars));
    }
    for member in &decl.members {
        let child = match &member.kind {
            MemberKind::Field { name, .. } => {
                let shown = if member.is_static { format!("${name}") } else { format!("@{name}") };
                symbol(&shown, SymbolKind::Field, member.span, chars)
            }
            MemberKind::Method { decl, .. } => symbol(&decl.name, SymbolKind::Method, member.span, chars),
            MemberKind::Constructor(_) => symbol("new", SymbolKind::Constructor, member.span, chars),
        };
        found.children.extend(child);
    }
    for sub in &decl.subcommands {
        found.children.extend(class(sub, sub.span, chars));
    }
    Some(found)
}

/// A declaration named `name` in `span`: its name is the first time it's
/// written there as a whole word. A span that starts after the name *(a
/// subcommand's starts at its `{`)* has it just before.
fn symbol(name: &str, kind: SymbolKind, span: Span, chars: &[char]) -> Option<Symbol> {
    let end = span.end.min(chars.len());
    let needle: Vec<char> = name.chars().collect();
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '?';
    let is_name = |i: usize| {
        chars[i..].starts_with(&needle) && (i == 0 || !word(chars[i - 1]) || !word(needle[0])) && chars.get(i + needle.len()).is_none_or(|c| !word(*c))
    };
    let start = span.start.min(end);
    let at = (start..end.saturating_sub(needle.len().saturating_sub(1)).max(start))
        .find(|&i| is_name(i))
        .or_else(|| (start.saturating_sub(80)..start).rev().find(|&i| is_name(i)))?;
    Some(Symbol { name: name.to_string(), kind, start: start.min(at), end, name_start: at, name_end: at + needle.len(), children: Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(symbols: &[Symbol], source: &str, depth: usize, out: &mut Vec<String>) {
        let chars: Vec<char> = source.chars().collect();
        for s in symbols {
            let name: String = chars[s.name_start..s.name_end].iter().collect();
            out.push(format!("{}{:?} {name}", "  ".repeat(depth), s.kind));
            shown(&s.children, source, depth + 1, out);
        }
    }

    fn lines(source: &str) -> Vec<String> {
        let mut out = Vec::new();
        shown(&outline(source), source, 0, &mut out);
        out
    }

    #[test]
    fn declarations_and_members() {
        let source = "use std/time;\nconst number $limit = 3;\nlet [$a, $b] = [1, 2];\npub string greet(string $name) = $name;\n\
            class Point {\n    pub number @x;\n    number $count = 0;\n    new(@x) {}\n    pub Point moved() = Point(@x + 1);\n}\n\
            enum Color { RED, GREEN }\ninterface IShape { number area(); }\ncommand Tool {\n    bool @verbose;\n    subcommand Add { string @name; }\n}\n";
        assert_eq!(
            lines(source),
            [
                "Constant $limit", "Variable $a", "Variable $b", "Function greet", "Class Point", "  Field @x", "  Field $count", "  Constructor new",
                "  Method moved", "Enum Color", "  EnumValue RED", "  EnumValue GREEN", "Interface IShape", "  Method area", "Command Tool",
                "  Field @verbose", "  Command Add", "    Field @name"
            ]
        );
        // `pub` is part of the declaration
        let pubbed = &outline(source)[3];
        assert_eq!(source.chars().skip(pubbed.start).take(3).collect::<String>(), "pub");
    }

    #[test]
    fn half_written_code() {
        assert_eq!(lines("number one() = 1;\nnumber two() = $x.\nnumber three() = 3;\n"), ["Function one", "Function two", "Function three"]);
        assert!(outline("'not closed").is_empty());
    }
}
