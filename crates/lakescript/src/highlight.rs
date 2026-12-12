//! Colors for Lakescript code, from its own lexer, so they always match the
//! language: ANSI colors for the interactive `lks`, and HTML for the code
//! blocks of `ferry doc` *(see Interactive in ideas/tooling/lks.md and
//! ideas/tooling/docs.md)*.
//!
//! It takes code that's half written, as it's typed: what the lexer can't
//! read *(i.e. a string not closed yet)* is colored by its first character.

use crate::token::{Keyword, StringPart, Token, TokenKind};

/// What a piece of code is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Spaces, operators and punctuation, and names with no other style.
    Plain,
    Keyword,
    /// Types: the built-in ones and any name that starts with a capital letter.
    Type,
    /// `$name` and `@name`.
    Variable,
    /// The name of a function or method that's called.
    Function,
    /// `name` in `name::`.
    Module,
    /// Strings, regexes, commands and word lists, without the code inside `{...}`.
    String,
    /// Numbers, `true`, `false`, `null`, and names in capitals *(i.e. an enum's `RED`)*.
    Literal,
    Comment,
}

/// Words that work as keywords in some places, though the lexer reads them as names.
const KEYWORD_NAMES: &[&str] = &["command", "static", "new", "override", "implement", "extends"];

/// The built-in types.
const TYPE_NAMES: &[&str] = &["any", "void", "never", "bool", "number", "string", "bytes", "regex", "range", "list", "map", "result", "type", "command"];

/// The pieces of `source`, in order and without gaps, as byte ranges with their style.
pub fn pieces(source: &str) -> Vec<(std::ops::Range<usize>, Style)> {
    let chars: Vec<char> = source.chars().collect();
    let styles = char_styles(&chars);
    let mut out: Vec<(std::ops::Range<usize>, Style)> = Vec::new();
    let mut byte = 0;
    for (c, style) in chars.iter().zip(styles) {
        let len = c.len_utf8();
        match out.last_mut() {
            Some((range, last)) if *last == style => range.end += len,
            _ => out.push((byte..byte + len, style)),
        }
        byte += len;
    }
    out
}

/// The code with ANSI colors, for a terminal. The basic 16 colors, so the
/// terminal's own theme chooses the real ones.
pub fn ansi(source: &str) -> String {
    let mut out = String::new();
    for (range, style) in pieces(source) {
        let text = &source[range];
        match ansi_code(style) {
            Some(code) => {
                // Each line on its own, so a color never runs past a line break
                for (i, line) in text.split('\n').enumerate() {
                    if i > 0 {
                        out.push('\n');
                    }
                    if !line.is_empty() {
                        out.push_str(&format!("\x1b[{code}m{line}\x1b[0m"));
                    }
                }
            }
            None => out.push_str(text),
        }
    }
    out
}

fn ansi_code(style: Style) -> Option<&'static str> {
    Some(match style {
        Style::Plain => return None,
        Style::Keyword => "35",
        Style::Type => "36",
        Style::Variable => "33",
        Style::Function => "34",
        Style::Module => "36",
        Style::String => "32",
        Style::Literal => "31",
        Style::Comment => "90",
    })
}

/// The code as HTML, each piece in a `<span>` whose class says its style
/// *(`k` keyword, `t` type, `v` variable, `f` function, `m` module, `s`
/// string, `l` literal, `c` comment)*, and the text escaped.
pub fn html(source: &str) -> String {
    let mut out = String::new();
    for (range, style) in pieces(source) {
        let text = escape(&source[range]);
        match html_class(style) {
            Some(class) => out.push_str(&format!("<span class=\"{class}\">{text}</span>")),
            None => out.push_str(&text),
        }
    }
    out
}

fn html_class(style: Style) -> Option<&'static str> {
    Some(match style {
        Style::Plain => return None,
        Style::Keyword => "k",
        Style::Type => "t",
        Style::Variable => "v",
        Style::Function => "f",
        Style::Module => "m",
        Style::String => "s",
        Style::Literal => "l",
        Style::Comment => "c",
    })
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The style of each character.
fn char_styles(chars: &[char]) -> Vec<Style> {
    let mut styles = vec![Style::Plain; chars.len()];
    let mut covered = vec![false; chars.len()];
    // What the lexer can read: all of it, or the part before its first error
    let mut end = chars.len();
    let tokens = loop {
        let text: String = chars[..end].iter().collect();
        match crate::lexer::tokenize(&text) {
            Ok(tokens) => break tokens,
            Err(e) => {
                let at = e.span.start.min(end);
                // The rest, colored by how it starts
                let rest = &chars[at..end];
                let style = if starts_string(rest) {
                    Style::String
                } else if rest.starts_with(&['/', '*']) {
                    Style::Comment
                } else {
                    Style::Plain
                };
                for i in at..end {
                    styles[i] = style;
                    covered[i] = true;
                }
                if at == 0 || at >= end {
                    break Vec::new();
                }
                end = at;
            }
        }
    };
    style_tokens(&tokens, &mut styles, &mut covered);
    // Comments and the shebang: what no token covers
    let mut i = 0;
    while i < end {
        if covered[i] {
            i += 1;
            continue;
        }
        let rest = &chars[i..end];
        let comment_end = if rest.starts_with(&['/', '/']) || (i == 0 && rest.starts_with(&['#', '!'])) {
            Some(rest.iter().position(|c| *c == '\n').map_or(end, |p| i + p))
        } else if rest.starts_with(&['/', '*']) {
            Some((2..rest.len()).find(|&p| rest[p - 1] == '*' && rest[p] == '/').map_or(end, |p| i + p + 1))
        } else {
            None
        };
        match comment_end {
            Some(stop) => {
                for s in &mut styles[i..stop] {
                    *s = Style::Comment;
                }
                i = stop;
            }
            None => i += 1,
        }
    }
    styles
}

/// Whether text starts with a string of any kind.
fn starts_string(rest: &[char]) -> bool {
    match rest {
        ['\'' | '"', ..] => true,
        ['f', '"', ..] => true,
        ['%', c, ..] => c.is_alphabetic(),
        _ => false,
    }
}

fn style_tokens(tokens: &[Token], styles: &mut [Style], covered: &mut [bool]) {
    for (i, token) in tokens.iter().enumerate() {
        let span = token.span.start.min(styles.len())..token.span.end.min(styles.len());
        for c in span.clone() {
            covered[c] = true;
        }
        let style = match &token.kind {
            TokenKind::Eof => continue,
            TokenKind::Keyword(Keyword::True | Keyword::False | Keyword::Null) => Style::Literal,
            TokenKind::Keyword(_) | TokenKind::TestOp(_) => Style::Keyword,
            TokenKind::Int(_) | TokenKind::Float(_) => Style::Literal,
            TokenKind::Variable(_) | TokenKind::Field(_) | TokenKind::At => Style::Variable,
            TokenKind::Str(_) | TokenKind::Regex { .. } | TokenKind::Bytes(_) | TokenKind::WordList(_) | TokenKind::FStr(_) | TokenKind::Command(_) => {
                Style::String
            }
            TokenKind::Ident(name) => {
                let next = tokens.get(i + 1).map(|t| &t.kind);
                let after_dot = i > 0 && matches!(tokens[i - 1].kind, TokenKind::Dot | TokenKind::QuestionDot);
                if !after_dot && KEYWORD_NAMES.contains(&name.as_str()) && !matches!(next, Some(TokenKind::LParen)) {
                    Style::Keyword
                } else if !after_dot && TYPE_NAMES.contains(&name.as_str()) {
                    Style::Type
                } else if name.len() > 1 && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') {
                    Style::Literal
                } else if name.starts_with(|c: char| c.is_ascii_uppercase()) {
                    Style::Type
                } else if matches!(next, Some(TokenKind::ColonColon)) {
                    Style::Module
                } else if matches!(next, Some(TokenKind::LParen)) {
                    Style::Function
                } else {
                    Style::Plain
                }
            }
            _ => Style::Plain,
        };
        for c in span {
            styles[c] = style;
        }
        // The code inside an f-string or a command, colored as code
        if let TokenKind::FStr(parts) | TokenKind::Command(parts) = &token.kind {
            for part in parts {
                if let StringPart::Code(inner) = part {
                    style_tokens(inner, styles, covered);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each piece that isn't plain, as `style:text`.
    fn styled(source: &str) -> Vec<String> {
        pieces(source).into_iter().filter(|(_, s)| *s != Style::Plain).map(|(r, s)| format!("{s:?}:{}", &source[r])).collect()
    }

    #[test]
    fn names_and_values() {
        assert_eq!(
            styled("let $x = time::now() + 1.5; // late\nstring greet(Point @p) = @p.name();"),
            [
                "Keyword:let", "Variable:$x", "Module:time", "Function:now", "Literal:1.5", "Comment:// late", "Type:string", "Function:greet", "Type:Point",
                "Variable:@p", "Variable:@p", "Function:name"
            ]
        );
        assert_eq!(styled("Color::RED == null"), ["Type:Color", "Literal:RED", "Literal:null"]);
    }

    #[test]
    fn code_inside_strings() {
        assert_eq!(styled("f\"hi {$name.upper()}!\""), ["String:f\"hi {", "Variable:$name", "Function:upper", "String:}!\""]);
    }

    #[test]
    fn code_half_written() {
        // A string not closed yet: the rest is a string
        assert_eq!(styled("outln('hi"), ["Function:outln", "String:'hi"]);
        assert_eq!(styled("1 /* not closed"), ["Literal:1", "Comment:/* not closed"]);
    }

    #[test]
    fn ansi_and_html() {
        assert_eq!(ansi("let $x"), "\x1b[35mlet\x1b[0m \x1b[33m$x\x1b[0m");
        assert_eq!(html("'<a>'"), "<span class=\"s\">'&lt;a&gt;'</span>");
        // Characters of more than one byte
        assert_eq!(styled("'ñü' + $x"), ["String:'ñü'", "Variable:$x"]);
    }
}
