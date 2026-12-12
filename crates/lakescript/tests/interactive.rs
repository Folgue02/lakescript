//! The engine of the interactive `lks` *(see Interactive in ideas/tooling/lks.md)*.

use lakescript::{CapturedOutput, Engine, Outcome, Shown, unfinished, with_semicolon};

/// Runs each line, giving what it showed: `value : type`, nothing, or `error: message`.
fn session(lines: &[&str]) -> (Vec<String>, String) {
    let out = CapturedOutput::new();
    let mut engine = Engine::with_output(out.clone());
    let shown = lines
        .iter()
        .map(|line| match engine.run_interactive(line) {
            Ok((_, Some(Shown { value, ty }))) => format!("{value} : {ty}"),
            Ok((_, None)) => String::new(),
            Err(e) => format!("error: {}", e.message),
        })
        .collect();
    (shown, out.text())
}

#[test]
fn a_value_is_shown_with_its_type() {
    let (shown, out) = session(&["[1, 2]", "'a' + 'b'", "{'k' => [1.5]}", "null", "outln('hi')", "let $x = 1;", "1 +"]);
    assert_eq!(
        shown,
        ["[1, 2] : list<number>", "'ab' : string", "{ 'k' => [1.5] } : map<string, list<number>>", "null : null", "", "", "error: expected an expression, found `;`"]
    );
    assert_eq!(out, "hi\n");
}

#[test]
fn declaring_again_replaces() {
    let (shown, _) = session(&[
        "let $x = 1;",
        "let $x = 'two';",
        "$x.upper()",
        "let $n = 1;",
        "let $n = $n + 1;",
        "$n",
        "number f() = 1;",
        "string f() = 'b';",
        "f()",
        "class P { pub number @x; }",
        "class P { pub string @y; }",
        "P('q').y",
        "use std/time;",
        "use std/time;",
        "time::Duration::of(minutes: 90)",
        "const [$a, $b] = [1, 2];",
        "const [$a, $b] = ['x', 'y'];",
        "$a + $b",
    ]);
    let values: Vec<&String> = shown.iter().filter(|s| !s.is_empty()).collect();
    assert_eq!(values, ["'TWO' : string", "2 : number", "'b' : string", "'q' : string", "1h30m : Duration", "'xy' : string"]);
    // Only at the prompt: a script still can't
    let mut engine = Engine::with_output(CapturedOutput::new());
    assert!(engine.run("let $x = 1; let $x = 2;").is_err());
}

#[test]
fn the_last_value_is_kept_in_underscore() {
    let (shown, _) = session(&["[1, 2, 3]", "$_.length()", "$_ * 10", "outln(1);", "$_", "$nope", "$_ + 1"]);
    assert_eq!(shown, ["[1, 2, 3] : list<number>", "3 : number", "30 : number", "", "30 : number", "error: `$nope` isn't declared", "31 : number"]);
}

#[test]
fn a_line_that_fails_changes_nothing() {
    let (shown, _) = session(&["let $x = 1;", "let $x = nothere;", "$x", "let $y = 'a';", "let $y = $y + 1;", "$y"]);
    assert_eq!(shown[2], "1 : number");
    assert_eq!(shown[5], "'a' : string");
}

#[test]
fn exit_ends_it() {
    let mut engine = Engine::with_output(CapturedOutput::new());
    assert_eq!(engine.run_interactive("exit(3)").unwrap().0, Outcome::Exit(3));
}

#[test]
fn what_is_unfinished() {
    for code in ["number f() {", "outln(1,", "[1,", "/* note", "\"\"\"text", "f\"{1 +"] {
        assert!(unfinished(code), "{code}");
    }
    // Errors, not code that goes on
    for code in ["outln(1)", "'not closed", "\"not closed", "}", "1 +"] {
        assert!(!unfinished(code), "{code}");
    }
}

#[test]
fn the_last_semicolon_can_be_left_out() {
    assert_eq!(with_semicolon("outln(1)"), "outln(1);");
    assert_eq!(with_semicolon("outln(1);"), "outln(1);");
    assert_eq!(with_semicolon("if (true) { outln(1); }"), "if (true) { outln(1); }");
    assert_eq!(with_semicolon("'not closed"), "'not closed");
}
