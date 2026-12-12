//! Talks to the real `lks-lsp` like an editor does: messages with a
//! `Content-Length` header on its stdin and stdout.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

struct Server {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next_id: i64,
}

impl Server {
    fn start() -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_lks-lsp"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("lks-lsp starts");
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut server = Server { child, input, output, next_id: 1 };
        server.request("initialize", json!({ "processId": null, "rootUri": null, "capabilities": {} }));
        server.notify("initialized", json!({}));
        server
    }

    fn send(&mut self, message: Value) {
        let text = message.to_string();
        write!(self.input, "Content-Length: {}\r\n\r\n{text}", text.len()).unwrap();
        self.input.flush().unwrap();
    }

    fn receive(&mut self) -> Value {
        let mut length = 0;
        loop {
            let mut line = String::new();
            self.output.read_line(&mut line).unwrap();
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some(n) = line.strip_prefix("Content-Length: ") {
                length = n.parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        self.output.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    /// Sends a request and waits for its response.
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let message = self.receive();
            if message["id"] == id {
                return message;
            }
        }
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    /// The next errors sent for a file.
    fn diagnostics_for(&mut self, path: &Path) -> Vec<Value> {
        let uri = uri(path);
        loop {
            let message = self.receive();
            if message["method"] == "textDocument/publishDiagnostics" && message["params"]["uri"] == uri {
                return message["params"]["diagnostics"].as_array().unwrap().clone();
            }
        }
    }

    fn open(&mut self, path: &Path, text: &str) {
        self.notify("textDocument/didOpen", json!({ "textDocument": { "uri": uri(path), "languageId": "lakescript", "version": 1, "text": text } }));
    }

    fn change(&mut self, path: &Path, text: &str, version: i64) {
        self.notify("textDocument/didChange", json!({ "textDocument": { "uri": uri(path), "version": version }, "contentChanges": [{ "text": text }] }));
    }

    fn at(&mut self, method: &str, path: &Path, line: u32, character: u32) -> Value {
        let response = self.request(method, json!({ "textDocument": { "uri": uri(path) }, "position": { "line": line, "character": character } }));
        assert!(response["error"].is_null(), "{response}");
        response["result"].clone()
    }

    fn stop(mut self) {
        let response = self.request("shutdown", Value::Null);
        assert!(response["error"].is_null(), "{response}");
        self.notify("exit", Value::Null);
        assert!(self.child.wait().unwrap().success());
    }
}

fn uri(path: &Path) -> String {
    format!("file://{}", path.display()).replace(' ', "%20")
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lks-lsp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

#[test]
fn errors_follow_what_is_typed() {
    let dir = temp("script");
    let script = dir.join("main.lks");
    std::fs::write(&script, "outln(1);\n").unwrap();
    let mut server = Server::start();
    // Not saved: the editor's text is what's checked
    server.open(&script, "const $x = 1;\nstring $s = $x;\n");
    let errors = server.diagnostics_for(&script);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0]["message"].as_str().unwrap().contains("`$s` is a string"), "{errors:?}");
    assert_eq!(errors[0]["range"]["start"], json!({ "line": 1, "character": 12 }));
    assert_eq!(errors[0]["severity"], 1);
    // Fixed: the error goes away
    server.change(&script, "const $x = 1;\nnumber $n = $x;\noutln($n);\n", 2);
    assert!(server.diagnostics_for(&script).is_empty());
    server.stop();
}

#[test]
fn errors_go_to_the_module_they_are_in() {
    let dir = temp("project");
    std::fs::write(dir.join("ferry.toml"), "[project]\nname = \"demo\"\nauthor = \"ana\"\nversion = \"0.1.0\"\nkind = \"application\"\n").unwrap();
    std::fs::create_dir_all(dir.join("src/ana/demo")).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let module = dir.join("src/ana/demo/util.lks");
    let script = dir.join("bin/demo.lks");
    std::fs::write(&module, "pub number twice(number $n) = $n * 2;\n").unwrap();
    std::fs::write(&script, "use ana/demo/util;\noutln(util::twice(2));\n").unwrap();
    let mut server = Server::start();
    server.open(&script, "use ana/demo/util;\noutln(util::twice(2));\n");
    assert!(server.diagnostics_for(&script).is_empty());
    // The module is changed in the editor, without saving: the error is in the module
    server.open(&module, "pub number twice(number $n) = 'two';\n");
    let errors = server.diagnostics_for(&module);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0]["message"].as_str().unwrap().contains("returns a number"), "{errors:?}");
    // It's checked as a module of the project, where only declarations go
    server.change(&module, "pub number twice(number $n) = $n * 2;\noutln('loaded');\n", 2);
    let errors = server.diagnostics_for(&module);
    assert!(errors.iter().any(|e| e["message"].as_str().unwrap().contains("only have declarations")), "{errors:?}");
    server.stop();
}

#[test]
fn it_answers_requests_it_does_not_know_and_shuts_down() {
    let mut server = Server::start();
    let response = server.request("textDocument/references", json!({ "textDocument": { "uri": "file:///x.lks" }, "position": { "line": 0, "character": 0 } }));
    assert!(!response["error"].is_null(), "{response}");
    server.stop();
}

#[test]
fn hover_shows_the_type_and_the_comment() {
    let dir = temp("hover");
    let script = dir.join("main.lks");
    let mut server = Server::start();
    let text = "/// Says hello\nstring greet(string $name) = f\"hi {$name}\";\nlet $words = ['a'];\noutln(greet($words.first() ?? 'ñ'));\n";
    server.open(&script, text);
    assert!(server.diagnostics_for(&script).is_empty());
    // On `greet`, and right after it
    for character in [6, 11] {
        let hover = server.at("textDocument/hover", &script, 3, character);
        let value = hover["contents"]["value"].as_str().unwrap();
        assert_eq!(value, "```lakescript\nstring greet(string $name)\n```\n\nSays hello", "{hover}");
        assert_eq!(hover["range"], json!({ "start": { "line": 3, "character": 6 }, "end": { "line": 3, "character": 11 } }));
    }
    let hover = server.at("textDocument/hover", &script, 3, 14);
    assert!(hover["contents"]["value"].as_str().unwrap().contains("list<string> $words"), "{hover}");
    let hover = server.at("textDocument/hover", &script, 3, 21);
    // A built-in method: its signature and its description, and nothing else
    let value = hover["contents"]["value"].as_str().unwrap();
    assert!(value.starts_with("```lakescript\n?string first()\n```\n\n") && !value.contains("A method of"), "{hover}");
    // Nothing there
    assert!(!server.at("textDocument/hover", &script, 3, 0).is_null());
    assert!(server.at("textDocument/hover", &script, 3, 32).is_null());
    server.stop();
}

#[test]
fn definitions_are_found_in_the_file_and_in_modules() {
    let dir = temp("definition");
    std::fs::write(dir.join("ferry.toml"), "[project]\nname = \"demo\"\nauthor = \"ana\"\nversion = \"0.1.0\"\nkind = \"application\"\n").unwrap();
    std::fs::create_dir_all(dir.join("src/ana/demo")).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let module = dir.join("src/ana/demo/Shape.lks");
    let script = dir.join("bin/demo.lks");
    std::fs::write(&module, "/// A shape\npub class Shape {\n    pub number @side;\n\n    pub number area() = @side * @side;\n}\n").unwrap();
    let text = "use ana/demo/Shape;\nconst $square = Shape(2);\noutln($square.area());\n";
    std::fs::write(&script, text).unwrap();
    let mut server = Server::start();
    server.open(&script, text);
    assert!(server.diagnostics_for(&script).is_empty());
    // A variable of the file
    let found = server.at("textDocument/definition", &script, 2, 8);
    assert_eq!(found["uri"], uri(&script));
    assert_eq!(found["range"], json!({ "start": { "line": 1, "character": 6 }, "end": { "line": 1, "character": 13 } }));
    // A method of a class in a module
    let found = server.at("textDocument/definition", &script, 2, 15);
    assert_eq!(found["uri"], uri(&module));
    assert_eq!(found["range"]["start"], json!({ "line": 4, "character": 15 }));
    let hover = server.at("textDocument/hover", &script, 1, 17);
    assert_eq!(hover["contents"]["value"], "```lakescript\nclass Shape\n```\n\nA shape");
    // In the module itself, `@side` goes to the field
    server.open(&module, &std::fs::read_to_string(&module).unwrap());
    let found = server.at("textDocument/definition", &module, 4, 25);
    assert_eq!(found["range"]["start"], json!({ "line": 2, "character": 15 }));
    server.stop();
}

#[test]
fn types_in_the_same_folder_need_no_use() {
    let dir = temp("siblings");
    std::fs::create_dir_all(dir.join("shop")).unwrap();
    let customer = dir.join("shop/Customer.lks");
    std::fs::write(&customer, "/// Who buys\npub class Customer {\n    pub string @name;\n}\n").unwrap();
    std::fs::write(dir.join("shop/Item.lks"), "pub class Item {\n    pub string @name;\n}\n").unwrap();
    let order = dir.join("shop/Order.lks");
    let text = "pub class Order {\n    pub Customer @customer;\n}\n";
    std::fs::write(&order, text).unwrap();
    let script = dir.join("main.lks");
    let mut server = Server::start();
    server.open(&order, text);
    assert!(server.diagnostics_for(&order).is_empty());
    let hover = server.at("textDocument/hover", &order, 1, 10);
    assert_eq!(hover["contents"]["value"], "```lakescript\nclass Customer\n```\n\nWho buys", "{hover}");
    let found = server.at("textDocument/definition", &order, 1, 10);
    assert_eq!(found["uri"], uri(&customer));
    // Completed without a `use` in its folder, and with one from another
    server.change(&order, "pub class Order {\n    pub Customer @customer;\n    pub It\n}\n", 2);
    server.diagnostics_for(&order);
    let found = server.at("textDocument/completion", &order, 2, 10);
    let item = found.as_array().unwrap().iter().find(|i| i["label"] == "Item").cloned().unwrap_or_else(|| panic!("no Item in {found}"));
    assert!(item["additionalTextEdits"].is_null(), "{item}");
    server.open(&script, "const $i = It\n");
    server.diagnostics_for(&script);
    let found = server.at("textDocument/completion", &script, 0, 13);
    let item = found.as_array().unwrap().iter().find(|i| i["label"] == "Item").cloned().unwrap();
    assert_eq!(item["additionalTextEdits"][0]["newText"], "use shop/Item;\n\n");
    server.stop();
}

/// The labels of a completion answer.
fn labels(result: &Value) -> Vec<String> {
    result.as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap().to_string()).collect()
}

#[test]
fn completion_while_typing() {
    let dir = temp("completion");
    let script = dir.join("main.lks");
    let mut server = Server::start();
    let class = "class Point {\n    pub number @x;\n    pub static Point origin() = Point(0);\n}\n";
    server.open(&script, &format!("{class}let $words = ['a'];\n"));
    server.diagnostics_for(&script);
    // `$words.`, not saved, with no `;` yet
    server.change(&script, &format!("{class}let $words = ['a'];\n$words.\n"), 2);
    let found = server.at("textDocument/completion", &script, 5, 7);
    let names = labels(&found);
    assert!(names.contains(&"push".to_string()) && names.contains(&"map".to_string()), "{names:?}");
    let push = found.as_array().unwrap().iter().find(|i| i["label"] == "push").unwrap();
    assert_eq!(push["detail"], "list<string> push(...string $values)");
    assert_eq!(push["textEdit"]["range"]["start"], json!({ "line": 5, "character": 7 }));
    // `$` alone: the variables, replacing the `$`
    server.change(&script, &format!("{class}let $words = ['a'];\noutln($);\n"), 3);
    let found = server.at("textDocument/completion", &script, 5, 7);
    assert_eq!(labels(&found), vec!["$words"]);
    assert_eq!(found[0]["textEdit"]["range"]["start"], json!({ "line": 5, "character": 6 }));
    // `Point::o`
    server.change(&script, &format!("{class}let $p = Point::o\n"), 4);
    let found = server.at("textDocument/completion", &script, 4, 17);
    assert_eq!(labels(&found), vec!["origin"]);
    // A word: names in scope and keywords
    server.change(&script, &format!("{class}ret\n"), 5);
    let names = labels(&server.at("textDocument/completion", &script, 4, 3));
    for expected in ["Point", "outln", "return", "string"] {
        assert!(names.contains(&expected.to_string()), "{expected}: {names:?}");
    }
    server.stop();
}

#[test]
fn completion_in_a_module_of_a_project() {
    let dir = temp("completion-project");
    std::fs::write(dir.join("ferry.toml"), "[project]\nname = \"demo\"\nauthor = \"ana\"\nversion = \"0.1.0\"\nkind = \"application\"\n").unwrap();
    std::fs::create_dir_all(dir.join("src/ana/demo")).unwrap();
    std::fs::write(dir.join("src/ana/demo/util.lks"), "pub number twice(number $n) = $n * 2;\n").unwrap();
    let module = dir.join("src/ana/demo/report.lks");
    let text = "use ana/demo/util;\n\npub string report(list<number> $values) {\n    let $total = $values.sum();\n    return f\"{util::}\";\n}\n";
    std::fs::write(&module, text).unwrap();
    let mut server = Server::start();
    server.open(&module, text);
    server.diagnostics_for(&module);
    let found = server.at("textDocument/completion", &module, 4, 20);
    assert_eq!(labels(&found), vec!["twice"]);
    // Inside the function: its parameter and variable
    let names = labels(&server.at("textDocument/completion", &module, 4, 14));
    assert!(names.contains(&"$values".to_string()) && names.contains(&"$total".to_string()), "{names:?}");
    server.stop();
}

#[test]
fn projects_that_cannot_be_used_say_why() {
    let dir = temp("project-problems");
    let manifest = "[project]\nname = \"demo\"\nauthor = \"ana\"\nversion = \"0.1.0\"\nkind = \"application\"\n\n[dependencies]\n";
    std::fs::write(dir.join("ferry.toml"), format!("{manifest}\"github:bob/strings\" = \"1.0.0\"\n")).unwrap();
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let script = dir.join("bin/demo.lks");
    let text = "use bob/strings/pad;\noutln(pad::left('a'));\n";
    std::fs::write(&script, text).unwrap();
    let mut server = Server::start();
    // A dependency that isn't downloaded: lks-lsp never downloads, so it says what does
    server.open(&script, text);
    let errors = server.diagnostics_for(&script);
    assert!(errors[0]["message"].as_str().unwrap().contains("isn't downloaded yet: `ferry check` or `ferry run` downloads it"), "{errors:?}");
    // A `ferry.toml` that can't be read
    std::fs::write(dir.join("ferry.toml"), format!("{manifest}\"bob/strings\" = \"1.0.0\"\n")).unwrap();
    server.change(&script, text, 2);
    let errors = server.diagnostics_for(&script);
    assert!(errors[0]["message"].as_str().unwrap().contains("isn't a package"), "{errors:?}");
    server.stop();
}

#[test]
fn signature_help_while_a_call_is_typed() {
    let dir = temp("signature");
    let script = dir.join("main.lks");
    let mut server = Server::start();
    let decl = "/// Says hello.\n///\n/// $name: who to greet\n/// $times: how many times\nstring greet(string $name, number $times = 1) = $name.repeat($times);\n";
    let text = format!("{decl}outln(greet('a, b', times: 2));\n");
    server.open(&script, &text);
    assert!(server.diagnostics_for(&script).is_empty());
    // In the first argument: the comma in the string doesn't count
    let help = server.at("textDocument/signatureHelp", &script, 5, 15);
    let signature = &help["signatures"][0];
    assert_eq!(signature["label"], "string greet(string $name, number $times = …)", "{help}");
    assert_eq!(signature["documentation"]["value"], "Says hello.");
    assert_eq!(signature["parameters"][0]["label"], json!([13, 25]));
    assert_eq!(signature["parameters"][0]["documentation"]["value"], "who to greet");
    assert_eq!(help["activeParameter"], 0);
    // A named argument is the parameter it names
    let help = server.at("textDocument/signatureHelp", &script, 5, 26);
    assert_eq!(help["activeParameter"], 1, "{help}");
    assert_eq!(help["signatures"][0]["parameters"][1]["documentation"]["value"], "how many times");
    // Outside the call there's none
    assert!(server.at("textDocument/signatureHelp", &script, 5, 3).is_null());
    server.stop();
}

#[test]
fn a_comment_for_a_parameter_that_isnt_there_is_a_warning() {
    let dir = temp("stale");
    let script = dir.join("main.lks");
    let mut server = Server::start();
    server.open(&script, "/// $nme: who\nvoid hi(string $name) { outln($name); }\n");
    let found = server.diagnostics_for(&script);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["severity"], 2);
    assert_eq!(found[0]["range"]["start"], json!({ "line": 0, "character": 4 }));
    assert!(found[0]["message"].as_str().unwrap().contains("`hi` has no parameter `$nme`"), "{found:?}");
    server.stop();
}

#[test]
fn use_paths_are_completed_and_their_folders_documented() {
    let dir = temp("use");
    std::fs::create_dir_all(dir.join("web")).unwrap();
    std::fs::write(dir.join("web/module.md"), "# The web part\n\nServers and their endpoints.\nOne module each.\n\nMore.\n").unwrap();
    std::fs::write(dir.join("web/api.lks"), "//! The endpoints.\n//! All of them.\n\npub number count() = 1;\n").unwrap();
    std::fs::write(dir.join("tools.lks"), "pub number one() = 1;\n").unwrap();
    let script = dir.join("main.lks");
    let mut server = Server::start();
    server.open(&script, "use web/api;\noutln(api::count());\n");
    assert!(server.diagnostics_for(&script).is_empty());
    // A folder in the path: its module.md
    let hover = server.at("textDocument/hover", &script, 0, 5);
    assert_eq!(hover["contents"]["value"], "```lakescript\nfolder web\n```\n\nServers and their endpoints.\nOne module each.", "{hover}");
    assert_eq!(hover["range"], json!({ "start": { "line": 0, "character": 4 }, "end": { "line": 0, "character": 7 } }));
    // A folder of the standard library: what's in it
    server.change(&script, "use std/format/json;\n", 5);
    server.diagnostics_for(&script);
    let hover = server.at("textDocument/hover", &script, 0, 5);
    let value = hover["contents"]["value"].as_str().unwrap();
    assert!(value.starts_with("```lakescript\nfolder std\n```\n\nThe standard library: ") && value.contains("`std/fs`"), "{hover}");
    let hover = server.at("textDocument/hover", &script, 0, 10);
    assert_eq!(hover["contents"]["value"], "```lakescript\nfolder std/format\n```\n\nA folder of the standard library: `std/format/csv`, `std/format/json`, `std/format/toml`.", "{hover}");
    server.change(&script, "use web/api;\noutln(api::count());\n", 6);
    server.diagnostics_for(&script);
    // The module: its `//!`
    let hover = server.at("textDocument/hover", &script, 0, 9);
    assert!(hover["contents"]["value"].as_str().unwrap().ends_with("The endpoints.\nAll of them."), "{hover}");
    // Completion of the path
    server.change(&script, "use \n", 2);
    server.diagnostics_for(&script);

    let found = server.at("textDocument/completion", &script, 0, 4);
    let items = found.as_array().unwrap();
    let detail = |label: &str| items.iter().find(|i| i["label"] == label).map(|i| i["detail"].clone()).unwrap_or_else(|| panic!("no {label} in {found}"));
    assert_eq!(detail("web"), "The web part");
    assert_eq!(detail("tools"), Value::Null);
    assert_eq!(detail("std"), "The standard library");
    server.change(&script, "use web/a\n", 3);
    server.diagnostics_for(&script);
    let found = server.at("textDocument/completion", &script, 0, 9);
    assert_eq!(labels(&found), ["api"]);
    assert_eq!(found[0]["detail"], "The endpoints.");
    assert_eq!(found[0]["textEdit"]["range"]["start"], json!({ "line": 0, "character": 8 }));
    server.change(&script, "use std/te\n", 4);
    server.diagnostics_for(&script);
    let found = server.at("textDocument/completion", &script, 0, 10);
    let names = labels(&found);
    assert!(names.contains(&"terminal".to_string()) && names.contains(&"test".to_string()) && names.contains(&"time".to_string()), "{names:?}");
    // Right after the `/`, which asks for completion by itself
    server.change(&script, "use std/\n", 5);
    server.diagnostics_for(&script);
    let names = labels(&server.at("textDocument/completion", &script, 0, 8));
    assert!(names.contains(&"fs".to_string()) && names.contains(&"format".to_string()), "{names:?}");
    // After a division, `/` finds nothing
    server.change(&script, "const $x = 4 /\n", 6);
    server.diagnostics_for(&script);
    assert_eq!(server.at("textDocument/completion", &script, 0, 14), json!([]));
    server.stop();
}

#[test]
fn completion_imports_types() {
    let dir = temp("imports");
    std::fs::write(dir.join("shapes.lks"), "pub class Circle {\n    pub number @r;\n}\npub class Square {\n    pub number @s;\n}\n").unwrap();
    std::fs::create_dir_all(dir.join("people")).unwrap();
    std::fs::write(dir.join("people/Person.lks"), "pub class Person {\n    pub string @name;\n}\n").unwrap();
    let script = dir.join("main.lks");
    let mut server = Server::start();
    server.open(&script, "use std/fs;\n\nconst $c = Ci\n");
    server.diagnostics_for(&script);
    let found = server.at("textDocument/completion", &script, 2, 13);
    let item = |label: &str| found.as_array().unwrap().iter().find(|i| i["label"] == label).cloned().unwrap_or_else(|| panic!("no {label} in {found}"));
    let circle = item("Circle");
    assert_eq!(circle["labelDetails"]["description"], "shapes");
    assert_eq!(circle["additionalTextEdits"][0]["newText"], "\nuse shapes::Circle;\n", "{circle}");
    assert_eq!(circle["additionalTextEdits"][0]["range"]["start"], json!({ "line": 1, "character": 0 }));
    // The standard library goes first, and a type module is imported as itself
    let date = item("Date");
    assert_eq!(date["additionalTextEdits"][0]["newText"], "use std/time::Date;\n");
    assert_eq!(item("Style")["additionalTextEdits"][0]["newText"], "use std/terminal/Style;\n");
    assert_eq!(item("Person")["additionalTextEdits"][0]["newText"], "\nuse people/Person;\n");
    // What's imported already isn't offered again, and a second name joins the braces
    server.change(&script, "use shapes::Circle;\n\nconst $c = Sq\n", 2);
    server.diagnostics_for(&script);
    let found = server.at("textDocument/completion", &script, 2, 13);
    let names = labels(&found);
    assert_eq!(names.iter().filter(|l| *l == "Circle").count(), 1, "{names:?}");
    let square = found.as_array().unwrap().iter().find(|i| i["label"] == "Square").unwrap();
    assert_eq!(square["additionalTextEdits"][0]["newText"], "use shapes::{Circle, Square};\n");
    // Only for a name that starts like a type
    server.change(&script, "const $c = ci\n", 3);
    server.diagnostics_for(&script);
    assert!(!labels(&server.at("textDocument/completion", &script, 0, 13)).contains(&"Circle".to_string()));
    server.stop();
}

/// Every error at once, not only the first one *(see Every error at once in ideas/tooling/lsp.md)*.
#[test]
fn every_error_at_once() {
    let dir = temp("every-error");
    let script = dir.join("main.lks");
    let mut server = Server::start();
    server.open(&script, "const number $a = 'one';\noutln($a);\nconst string $s = 2;\nvoid f() {\n    outln($nope);\n}\n");
    let errors = server.diagnostics_for(&script);
    let lines: Vec<&Value> = errors.iter().map(|e| &e["range"]["start"]["line"]).collect();
    assert_eq!(lines, [&json!(0), &json!(2), &json!(4)], "{errors:?}");
    // A syntax error and the type errors of the rest
    server.change(&script, "const number $a = 'one';\noutln(1\nconst string $s = 2;\n", 2);
    let errors = server.diagnostics_for(&script);
    let messages: Vec<&str> = errors.iter().map(|e| e["message"].as_str().unwrap()).collect();
    assert_eq!(messages.len(), 3, "{messages:?}");
    assert!(messages[0].contains("expected `)`") && messages[1].contains("`$a` is a number") && messages[2].contains("`$s` is a string"), "{messages:?}");
    server.stop();
}

#[test]
fn every_error_of_a_module_of_a_project() {
    let dir = temp("every-error-project");
    std::fs::write(dir.join("ferry.toml"), "[project]\nname = \"demo\"\nauthor = \"ana\"\nversion = \"0.1.0\"\nkind = \"application\"\n").unwrap();
    std::fs::create_dir_all(dir.join("src/ana/demo")).unwrap();
    let module = dir.join("src/ana/demo/util.lks");
    std::fs::write(&module, "pub number one() = 1;\n").unwrap();
    let mut server = Server::start();
    server.open(&module, "pub number one() = 'one';\npub number two() = 2;\npub string three() = 3;\n");
    let errors = server.diagnostics_for(&module);
    let lines: Vec<&Value> = errors.iter().map(|e| &e["range"]["start"]["line"]).collect();
    assert_eq!(lines, [&json!(0), &json!(2)], "{errors:?}");
    server.stop();
}

/// The names of the parameters, at the start of an argument *(i.e. `times:` in `greet('a', |)`)*.
#[test]
fn named_arguments_are_completed() {
    let dir = temp("named-arguments");
    let script = dir.join("main.lks");
    let mut server = Server::start();
    let decl = "string greet(string $name, number $times = 1, bool $loud = false) = $loud ? $name.upper().repeat($times) : $name.repeat($times);\n";
    let complete = |server: &mut Server, call: &str| -> Vec<String> {
        let text = format!("{decl}outln({call});\n");
        server.change(&script, &text, 2);
        let _ = server.diagnostics_for(&script);
        let column = "outln(".len() + call.find('|').unwrap();
        let text = text.replacen('|', "", 1);
        server.change(&script, &text, 3);
        let _ = server.diagnostics_for(&script);
        let result = server.at("textDocument/completion", &script, 1, column as u32);
        labels(&result).into_iter().filter(|l| l.ends_with(':')).collect()
    };
    server.open(&script, &format!("{decl}outln(greet('a'));\n"));
    assert!(server.diagnostics_for(&script).is_empty());
    // After a positional argument, the ones after it
    assert_eq!(complete(&mut server, "greet('a', |)"), ["times:", "loud:"]);
    // Without the ones already named, and with the start of a name written
    assert_eq!(complete(&mut server, "greet('a', loud: true, t|)"), ["times:"]);
    assert_eq!(complete(&mut server, "greet(|)"), ["name:", "times:", "loud:"]);
    // Not after `name:`, where its value goes, and not outside a call
    assert!(complete(&mut server, "greet('a', times: |)").is_empty());
    assert!(complete(&mut server, "greet('a') + |").is_empty());
    server.stop();
}

/// A lowercase module's folder, named like it, needs no `use` for its types *(i.e. `config.lks` and `config/AppConfig.lks`)*.
#[test]
fn completion_needs_no_use_for_the_folder_named_like_the_module() {
    let dir = temp("named-folder");
    std::fs::create_dir_all(dir.join("config")).unwrap();
    std::fs::write(dir.join("config/AppConfig.lks"), "pub class AppConfig {\n    pub string @name = 'app';\n}\n").unwrap();
    std::fs::create_dir_all(dir.join("people")).unwrap();
    std::fs::write(dir.join("people/Person.lks"), "pub class Person {\n    pub string @name;\n}\n").unwrap();
    let module = dir.join("config.lks");
    let mut server = Server::start();
    server.open(&module, "pub AppConfig load() = AppConfig();\nconst $p = App\n");
    server.diagnostics_for(&module);
    let found = server.at("textDocument/completion", &module, 1, 14);
    let item = |label: &str| found.as_array().unwrap().iter().find(|i| i["label"] == label).cloned().unwrap_or_else(|| panic!("no {label} in {found}"));
    assert!(item("AppConfig")["additionalTextEdits"].is_null(), "{}", item("AppConfig"));
    // Another folder still gets its `use`
    assert_eq!(item("Person")["additionalTextEdits"][0]["newText"], "use people/Person;\n\n");
    server.stop();
}

/// What's never used is a warning in the editor, with errors in the same list.
#[test]
fn warnings_for_what_is_never_used() {
    let dir = temp("warnings");
    let script = dir.join("main.lks");
    let mut server = Server::start();
    server.open(&script, "use std/fs;\nconst $unused = 1;\nconst number $bad = 'x';\noutln($bad);\n");
    let found = server.diagnostics_for(&script);
    let shown: Vec<(i64, i64)> = found.iter().map(|d| (d["range"]["start"]["line"].as_i64().unwrap(), d["severity"].as_i64().unwrap())).collect();
    assert!(shown.contains(&(0, 2)) && shown.contains(&(1, 2)) && shown.contains(&(2, 1)), "{found:?}");
    server.change(&script, "const $_unused = 1;\n", 2);
    assert!(server.diagnostics_for(&script).is_empty());
    server.stop();
}

/// A file that what it uses loads back *(i.e. `Customer.lks`, whose `Order`
/// has a `Customer`)* is checked as that module, so its class is one type.
#[test]
fn a_file_its_own_modules_use_is_checked_as_a_module() {
    let dir = temp("used-back");
    let customer = dir.join("Customer.lks");
    let text = "/// Who buys\npub class Customer {\n    pub string @name;\n\n    pub Order order(string $item) = Order($item, @);\n}\n";
    std::fs::write(&customer, text).unwrap();
    std::fs::write(dir.join("Order.lks"), "pub class Order {\n    pub string @item;\n    pub Customer @customer;\n}\n").unwrap();
    let mut server = Server::start();
    server.open(&customer, text);
    assert_eq!(server.diagnostics_for(&customer), Vec::<Value>::new());
    let hover = server.at("textDocument/hover", &customer, 4, 38);
    assert!(hover["contents"]["value"].as_str().unwrap().contains("class Order"), "{hover}");
    // Its errors are still in the file, and completion works in it
    let broken = "pub class Customer {\n    pub string @name;\n\n    pub number twice() = @name * 2;\n    pub Order order(string $item) = Order($item, @);\n}\n";
    server.change(&customer, broken, 2);
    let errors = server.diagnostics_for(&customer);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0]["message"].as_str().unwrap().contains("`*` needs numbers"), "{errors:?}");
    assert_eq!(errors[0]["range"]["start"], json!({ "line": 3, "character": 25 }));
    let typing = "pub class Customer {\n    pub string @name;\n\n    pub Order order(string $item) = Order($item, @);\n    pub string shout() = @name.\n}\n";
    server.change(&customer, typing, 3);
    server.diagnostics_for(&customer);
    let found = server.at("textDocument/completion", &customer, 4, 31);
    assert!(labels(&found).contains(&"upper".to_string()), "{found}");
    server.stop();
}

/// `implement ITagged;` in a class, in the editor: no errors, hover and
/// definitions on its interfaces, and completion of them and of their methods.
#[test]
fn interfaces_implemented_without_a_block() {
    let dir = temp("implement");
    let script = dir.join("main.lks");
    let text = "/// Has a tag\ninterface ITagged {\n    string tag() = 'untitled';\n}\ninterface IArchived {}\nclass Note {\n    pub string @text;\n    implement ITagged;\n    implement IArchived;\n}\noutln(Note('a').tag());\n";
    let mut server = Server::start();
    server.open(&script, text);
    assert_eq!(server.diagnostics_for(&script), Vec::<Value>::new());
    let hover = server.at("textDocument/hover", &script, 7, 16);
    assert_eq!(hover["contents"]["value"], "```lakescript\ninterface ITagged\n```\n\nHas a tag", "{hover}");
    let found = server.at("textDocument/definition", &script, 8, 16);
    assert_eq!(found["range"]["start"], json!({ "line": 4, "character": 10 }), "{found}");
    // The interface's methods are the object's
    let typing = text.replace("outln(Note('a').tag());", "outln(Note('a').);");
    server.change(&script, &typing, 2);
    server.diagnostics_for(&script);
    let found = server.at("textDocument/completion", &script, 10, 16);
    assert!(labels(&found).contains(&"tag".to_string()), "{found}");
    // While it's typed, the interfaces are completed
    let typing = text.replace("    implement ITagged;", "    implement ITa");
    server.change(&script, &typing, 3);
    server.diagnostics_for(&script);
    let found = server.at("textDocument/completion", &script, 7, 17);
    assert!(labels(&found).contains(&"ITagged".to_string()), "{found}");
    server.stop();
}

/// `unimplemented` in the editor: a warning where it is, and completed as a
/// keyword, with `NotImplemented` among the types.
#[test]
fn unimplemented_in_the_editor() {
    let dir = temp("unimplemented");
    let script = dir.join("main.lks");
    let mut server = Server::start();
    let text = "number area() = unimplemented 'the area';\nconst $n = 1;\nassert $n > 0, 'positive';\noutln(area());\n";
    server.open(&script, text);
    let found = server.diagnostics_for(&script);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0]["severity"].as_i64(), found[0]["range"]["start"].clone()), (Some(2), json!({ "line": 0, "character": 16 })), "{found:?}");
    // While it's typed
    server.change(&script, "number area() = unimp\n", 2);
    server.diagnostics_for(&script);
    assert!(labels(&server.at("textDocument/completion", &script, 0, 21)).contains(&"unimplemented".to_string()));
    server.change(&script, "try { outln(1); } catch (NotImp\n", 3);
    server.diagnostics_for(&script);
    assert!(labels(&server.at("textDocument/completion", &script, 0, 31)).contains(&"NotImplemented".to_string()));
    server.stop();
}

/// Completion in the `{...}` of an f-string, also before its `}` is typed,
/// since editors don't close it inside a string.
#[test]
fn completion_inside_f_strings() {
    let dir = temp("fstrings");
    let script = dir.join("main.lks");
    let mut server = Server::start();
    for (text, column) in [
        ("const $name = 'a';\noutln(f\"hi {$name.}\");\n", 18),
        ("const $name = 'a';\noutln(f\"hi {$name.\");\n", 18),
        ("const $name = 'a';\noutln(f\"hi {$name.up\");\n", 20),
        ("const $name = 'a';\noutln(f\"{'}'} {{ hi {$name.\");\n", 27),
    ] {
        server.open(&script, text);
        let found = server.at("textDocument/completion", &script, 1, column);
        assert!(labels(&found).contains(&"upper".to_string()), "{text}: {found}");
    }
    server.change(&script, "const $name = 'a';\noutln(f\"hi {$\");\n", 10);
    let found = server.at("textDocument/completion", &script, 1, 13);
    assert_eq!(labels(&found), ["$name"]);
    server.stop();
}

/// Completion of what a `use` line imports, after `::` and in its `{...}`.
#[test]
fn completion_of_what_a_use_line_imports() {
    let dir = temp("use-items");
    let script = dir.join("main.lks");
    std::fs::write(dir.join("tools.lks"), "pub string shout(string $s) = $s.upper();\npub const number $LOUD = 3;\nstring hidden() = '';\n").unwrap();
    let mut server = Server::start();
    let cases = [
        ("use tools::sh\n", 13, vec!["$LOUD", "shout"]),
        ("use tools::{sh\n", 14, vec!["$LOUD", "shout"]),
        // The ones already listed aren't offered again
        ("use tools::{shout, \n", 19, vec!["$LOUD"]),
        ("use tools::{shout as s, $L}\noutln(1);\n", 26, vec!["$LOUD"]),
    ];
    for (text, column, expected) in cases {
        server.open(&script, text);
        let found = server.at("textDocument/completion", &script, 0, column);
        assert_eq!(labels(&found), expected, "{text}");
    }
    // The `$` is replaced with the name
    let found = server.at("textDocument/completion", &script, 0, 26);
    assert_eq!(found[0]["textEdit"]["range"]["start"]["character"], 24, "{found}");
    // And the standard library's
    server.change(&script, "use std/fs::{re\n", 20);
    let found = server.at("textDocument/completion", &script, 0, 15);
    assert!(labels(&found).contains(&"read".to_string()), "{found}");
    server.stop();
}

/// A variable used only in a line with a syntax error isn't "never used":
/// the line is skipped while it's written, but it still uses it.
#[test]
fn a_variable_in_a_line_with_a_syntax_error_is_used() {
    let dir = temp("skipped");
    let script = dir.join("main.lks");
    let text = "const $count = <number, number>{};\nfor ($number in [1, 2]) {\n    if ($number in $count)\n        $count[$number]++;\n    else\n        $count[$number] = 0;\n}\nconst $later = 1;\noutln(f\"{$later + }\");\n";
    let mut server = Server::start();
    server.open(&script, text);
    let found = server.diagnostics_for(&script);
    let messages: Vec<&str> = found.iter().map(|d| d["message"].as_str().unwrap()).collect();
    assert!(messages.iter().any(|m| m.contains("found `in`")), "{messages:?}");
    assert!(messages.iter().all(|m| !m.contains("never used")), "{messages:?}");
    // A variable that's really never used still is
    server.change(&script, &text.replace("const $later = 1;", "const $later = 1;\nconst $unused = 2;"), 2);
    let found = server.diagnostics_for(&script);
    let messages: Vec<&str> = found.iter().map(|d| d["message"].as_str().unwrap()).collect();
    assert!(messages.iter().any(|m| m.starts_with("`$unused` is never used")), "{messages:?}");
    assert_eq!(messages.iter().filter(|m| m.contains("never used")).count(), 1, "{messages:?}");
    server.stop();
}

/// Nothing is completed in the text of a string or in a comment, only in the code of an f-string's `{...}`.
#[test]
fn no_completion_in_strings_and_comments() {
    let dir = temp("strings");
    let script = dir.join("main.lks");
    let mut server = Server::start();
    for (text, column) in [
        ("const $p = 'a';\noutln('x $p.');\n", 11),
        ("const $p = 'a';\noutln('x ');\n", 9),
        ("const $p = 'a';\noutln(f\"x $p.\");\n", 12),
        ("const $p = 'a';\noutln(f\"{'x $p.'}\");\n", 14),
        ("const $p = 'a';\noutln(1); // $p.\n", 15),
    ] {
        server.open(&script, text);
        let found = server.at("textDocument/completion", &script, 1, column);
        assert!(labels(&found).is_empty(), "{text}: {found}");
    }
    // But in the code of an f-string, also after a call and `?.`
    for (text, column, wanted) in [
        ("const $l = [1];\noutln(f\"{$l.first()?.}\");\n", 21, "abs"),
        ("const $p = 'a';\noutln(f\"a {$p.upper().}\");\n", 22, "lower"),
        ("const $p = 'a';\noutln(f\"a {$p} and {\");\n", 20, "$p"),
        ("const $p = 'a';\noutln(f\"a {}\");\n", 11, "$p"),
    ] {
        server.open(&script, text);
        let found = server.at("textDocument/completion", &script, 1, column);
        assert!(labels(&found).contains(&wanted.to_string()), "{text}: {found}");
    }
    server.stop();
}

/// A project with a type module and a module that uses it.
fn people_project(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let dir = temp(name);
    std::fs::write(dir.join("ferry.toml"), "[project]\nname = \"demo\"\nauthor = \"ana\"\nversion = \"0.1.0\"\nkind = \"application\"\n").unwrap();
    std::fs::create_dir_all(dir.join("src/ana/demo/people")).unwrap();
    let person = dir.join("src/ana/demo/people/Person.lks");
    std::fs::write(&person, "pub class Person {\n    pub string @name;\n    new(@name) {}\n    pub string greet() = 'hi ' + @name;\n}\n").unwrap();
    let app = dir.join("src/ana/demo/app.lks");
    std::fs::write(
        &app,
        "use ana/demo/people/Person;\nuse ana/demo/people/Person as P;\n\npub string hello() = Person(name: 'x').greet() + P('y').name.upper();\npub number twice(number $n) = $n * 2;\npub number thrice(number $n) = $n * 3;\n",
    )
    .unwrap();
    (dir, person, app)
}

fn rename(server: &mut Server, path: &Path, line: u32, character: u32, new_name: &str) -> Value {
    server.request("textDocument/rename", json!({ "textDocument": { "uri": uri(path) }, "position": { "line": line, "character": character }, "newName": new_name }))
}

/// The edits of a rename, as `file:line:character new text`, and the files it renames.
fn changes(edit: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for change in edit["documentChanges"].as_array().unwrap() {
        if change["kind"] == "rename" {
            let name = |u: &Value| u.as_str().unwrap().rsplit('/').next().unwrap().to_string();
            out.push(format!("rename {} {}", name(&change["oldUri"]), name(&change["newUri"])));
            continue;
        }
        let file = change["textDocument"]["uri"].as_str().unwrap().rsplit('/').next().unwrap().to_string();
        for e in change["edits"].as_array().unwrap() {
            out.push(format!("{file}:{}:{} {}", e["range"]["start"]["line"], e["range"]["start"]["character"], e["newText"].as_str().unwrap()));
        }
    }
    // The file renames go last, after the edits of the files
    out.sort_by_key(|c| (c.starts_with("rename"), c.clone()));
    out
}

#[test]
fn the_outline_of_a_file() {
    let (_, person, _) = people_project("outline");
    let mut server = Server::start();
    let text = std::fs::read_to_string(&person).unwrap();
    server.open(&person, &text);
    server.diagnostics_for(&person);
    let response = server.request("textDocument/documentSymbol", json!({ "textDocument": { "uri": uri(&person) } }));
    let class = &response["result"][0];
    assert_eq!(class["name"], "Person");
    assert_eq!(class["selectionRange"]["start"], json!({ "line": 0, "character": 10 }));
    let members: Vec<&str> = class["children"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(members, ["@name", "new", "greet"]);
    server.stop();
}

#[test]
fn references_are_found_in_every_file_of_the_project() {
    let (_, person, app) = people_project("references");
    let mut server = Server::start();
    let text = std::fs::read_to_string(&person).unwrap();
    server.open(&person, &text);
    server.diagnostics_for(&person);
    // `@name`: its declaration, `new(@name)`, its use in `greet`, and in app.lks, which isn't open, the named argument and `.name`
    let response = server.request(
        "textDocument/references",
        json!({ "textDocument": { "uri": uri(&person) }, "position": { "line": 1, "character": 17 }, "context": { "includeDeclaration": true } }),
    );
    let mut found: Vec<String> = response["result"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| format!("{}:{}:{}", l["uri"].as_str().unwrap().rsplit('/').next().unwrap(), l["range"]["start"]["line"], l["range"]["start"]["character"]))
        .collect();
    found.sort();
    assert_eq!(found, ["Person.lks:1:15", "Person.lks:2:8", "Person.lks:3:33", "app.lks:3:28", "app.lks:3:56"], "{response}");
    // The class: also the `use` lines that name its file
    let response = server.request(
        "textDocument/references",
        json!({ "textDocument": { "uri": uri(&person) }, "position": { "line": 0, "character": 12 }, "context": { "includeDeclaration": false } }),
    );
    assert_eq!(response["result"].as_array().unwrap().len(), 4, "{response}");
    let _ = app;
    server.stop();
}

#[test]
fn rename_changes_the_whole_project() {
    let (_, person, app) = people_project("rename");
    let mut server = Server::start();
    let text = std::fs::read_to_string(&app).unwrap();
    server.open(&app, &text);
    server.diagnostics_for(&app);
    // A field, from where it's used: `$` and `@` stay as they were
    let prepared = server.at("textDocument/prepareRename", &app, 3, 30);
    assert_eq!(prepared["placeholder"], "name", "{prepared}");
    let edit = rename(&mut server, &app, 3, 30, "title");
    assert_eq!(changes(&edit["result"]), ["Person.lks:1:16 title", "Person.lks:2:9 title", "Person.lks:3:34 title", "app.lks:3:28 title", "app.lks:3:56 title"], "{edit}");
    // A type module: its file, and the `use` lines, but not the name given with `as`
    let edit = rename(&mut server, &app, 3, 22, "Human");
    assert_eq!(
        changes(&edit["result"]),
        ["Person.lks:0:10 Human", "app.lks:0:20 Human", "app.lks:1:20 Human", "app.lks:3:21 Human", "rename Person.lks Human.lks"],
        "{edit}"
    );
    let alias = rename(&mut server, &app, 3, 49, "Q");
    assert!(alias["error"]["message"].as_str().is_some_and(|m| m.contains("given with `as`")), "{alias}");
    // A rename that would change what the code means is refused
    let clash = rename(&mut server, &app, 4, 12, "thrice");
    assert!(clash["error"]["message"].as_str().unwrap().starts_with("renaming `twice` to `thrice` would break"), "{clash}");
    let parameter = rename(&mut server, &app, 4, 26, "count");
    assert_eq!(changes(&parameter["result"]), ["app.lks:4:25 count", "app.lks:4:31 count"], "{parameter}");
    let builtin = server.request("textDocument/prepareRename", json!({ "textDocument": { "uri": uri(&app) }, "position": { "line": 3, "character": 63 } }));
    assert!(builtin["error"]["message"].as_str().unwrap().contains("built into Lakescript"), "{builtin}");
    let wrong = rename(&mut server, &app, 4, 12, "two words");
    assert!(wrong["error"]["message"].as_str().unwrap().contains("can't be a name"), "{wrong}");
    // Nothing was written: the editor applies the edits
    assert!(std::fs::read_to_string(&person).unwrap().contains("@name"));
    server.stop();
}
