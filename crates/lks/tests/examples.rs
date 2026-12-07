//! Runs every script in `examples/` with the real `lks`, so the examples
//! always work with the current interpreter.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn lks(args: &[&str], input: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lks"));
    command.args(args).current_dir(root()).env_remove("GREETING");
    command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    if let Some(text) = input {
        use std::io::Write;
        child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    }
    child.wait_with_output().unwrap()
}

fn run_ok(args: &[&str]) -> String {
    let output = lks(args, None);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{args:?} failed with {:?}\nstdout:\n{stdout}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}

#[test]
fn every_example_is_listed_and_tested() {
    let readme = std::fs::read_to_string(root().join("examples/README.md")).unwrap();
    let mut scripts = Vec::new();
    for entry in std::fs::read_dir(root().join("examples")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "lks") {
            scripts.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    let tests = std::fs::read_to_string(root().join(file!())).unwrap();
    for script in scripts {
        assert!(readme.contains(&format!("]({script})")), "{script} isn't listed in examples/README.md");
        assert!(tests.contains(&format!("examples/{script}")), "{script} isn't run by this test");
    }
}

/// `lks --check` passes every example without running it, and says nothing,
/// but for the `unimplemented` that `errors.lks` shows, which warns.
#[test]
fn every_example_checks_without_running() {
    for entry in std::fs::read_dir(root().join("examples")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "lks") {
            let script = format!("examples/{}", path.file_name().unwrap().to_string_lossy());
            let output = lks(&["--color", "never", "--check", &script], None);
            let said = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{script}: {said}");
            let warnings: Vec<&str> = said.lines().filter(|l| l.starts_with("warning:") || l.starts_with("error:")).collect();
            let expected: &[&str] = if script == "examples/errors.lks" {
                &["warning: this isn't implemented yet: `unimplemented` throws a `NotImplemented` when it runs"]
            } else {
                &[]
            };
            assert!(output.stdout.is_empty() && warnings == expected, "{script} said something:\n{said}");
        }
    }
}

#[test]
fn language_examples() {
    for (script, expected) in [
        ("examples/hello.lks", "Sum of squares: 14"),
        ("examples/features.lks", "First 10 primes: [2, 3, 5, 7, 11, 13, 17, 19, 23, 29]"),
        ("examples/closures.lks", "The counter is at 3"),
        ("examples/closures.lks", "7 is odd: true"),
        ("examples/closures.lks", " letters in all"),
        ("examples/classes.lks", "home is 5 away"),
        ("examples/classes.lks", "#1 write the docs (1 notes)"),
        ("examples/classes.lks", "rex says woof!"),
        ("examples/interfaces.lks", "Total area: 31.78"),
        ("examples/enums.lks", "['. DEBUG', 'i INFO', '! WARNING', 'x ERROR']"),
        ("examples/enums.lks", "EARTH: a year is 365 days, mass 1"),
        ("examples/enums.lks", "['quiet', 'loud', 'not set']"),
        ("examples/enums.lks", "[2, Level::DEBUG, true]\n[Level::DEBUG, Level::WARNING, Level::ERROR]\n[Level::WARNING, Level::DEBUG, Level::ERROR]\n"),
        ("examples/generics.lks", "FIX THE BUG"),
        ("examples/generics.lks", "8081 PORT"),
        ("examples/generics.lks", "Vector(x: 3, y: 6)"),
        ("examples/shop/main.lks", "book for Ana (paid)"),
        ("examples/shop/main.lks", "Ana spent 19.99"),
        ("examples/operators.lks", "16.49 EUR"),
        ("examples/operators.lks", "[1 EUR, 3 EUR, 5 EUR]"),
        ("examples/operators.lks", "three: 37.5 EUR"),
        ("examples/operators.lks", "[true, true]"),
        ("examples/interfaces.lks", "a square with sides of 3"),
        ("examples/interfaces.lks", "['untitled', true]"),
        ("examples/conversions.lks", "[255, 136, 0]\n#808080\n#336699\n#ffffff\n['#000000', null]\nnot a color: 'orange'\ntrue\n"),
        ("examples/control_flow.lks", "['child', 'teenager', 'adult']"),
        ("examples/control_flow.lks", "1. Ana, 30\n2. Bo, 25\nLima is at -12, -77\nOslo is at 60, 11\n"),
        ("examples/strings.lks", "['userAccountName', 'user_account_name', 'user-account-name', 'User Account Name']"),
        ("examples/collections.lks", "['notes.txt', 'app.log']\n['todo.txt', 'error.log']\n['app.log', 'photo.jpg', 'todo.txt']\n"),
        ("examples/collections.lks", "{ 'a' => 3, 'b' => 1, 'c' => 1 }"),
        ("examples/collections.lks", "[[1, 'fig'], [2, 'pear'], [2, 'apple']]\n4\n"),
        ("examples/patterns.lks", "Year 2026, month 11, day 19"),
        ("examples/errors.lks", "app.json: `port` is missing (the key was port)"),
        ("examples/errors.lks", "ConfigError: the port must be a number"),
        ("examples/errors.lks", "Bad port '99999': 99999 isn't a valid port"),
        ("examples/errors.lks", "https\ntrue"),
        ("examples/errors.lks", "not implemented yet: exporting as xml"),
        ("examples/errors.lks", "assert failed: there must be at least one retry\n  condition: $retries > 0\n  left:  0\n  right: 0"),
        ("examples/errors.lks", "'eighty' isn't a number, through 3 calls:\n  at the script (errors.lks:104:5)\n  at portOf (errors.lks:101:46)\n  at portNumber (errors.lks:100:36)\n"),
        ("examples/types.lks", "the string 'hi'"),
        ("examples/types.lks", "Longest: Ana"),
    ] {
        let out = run_ok(&[script]);
        assert!(out.contains(expected), "{script} didn't print {expected:?}:\n{out}");
    }
}

#[test]
fn system_examples() {
    let commands = run_ok(&["examples/commands.lks"]);
    assert!(commands.contains("<a file; echo hacked>"), "{commands}");
    assert!(commands.contains("[a|b][$HOME][*]"), "{commands}");
    assert!(commands.contains("['and more', 'saved']"), "{commands}");
    assert!(commands.contains("HAPPY"), "{commands}");
    assert!(run_ok(&["examples/files.lks"]).contains("Cleaned up: true"));
    let json = run_ok(&["examples/json.lks"]);
    assert!(json.contains("lakescript by folgue02, indent 4"));
    assert!(json.contains("['start', 'stop']"));
    assert!(json.contains("lakescript: 2 keywords\nferry: 0 keywords"), "{json}");
    assert!(json.contains("{\"name\":\"lakescript\",\"keywords\":[\"scripts\",\"types\"]}\nlakescript\n"), "{json}");
    let csv = run_ok(&["examples/csv.lks"]);
    assert!(csv.contains("Smith, John | 17 | Boston"), "{csv}");
    assert!(csv.contains("{ 'Lisbon' => 2, 'Boston' => 1 }"), "{csv}");
    assert!(csv.contains("name,age\n\"Smith, John\",17\nAna,34\nBo,51\n"), "{csv}");
    assert!(csv.contains("name;score\nAna;9.5\n"), "{csv}");
    assert_eq!(run_ok(&["examples/time.lks"]), "4999950000\ntimed it\n999 squares\nand timed them\n[1h30m, 3h, 2h15m, 90]\n");
    let modules = run_ok(&["examples/modules/main.lks"]);
    assert!(modules.contains("The Module System"));
    assert!(modules.contains("8 4"));
    assert!(modules.contains("math::average ran 2 times"));
}

/// A server that answers every request with the same JSON, for `examples/http.lks`.
fn json_server() -> String {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line.trim() != "" {
                line.clear();
            }
            let body = r#"{"name": "lake", "stars": 3}"#;
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    address
}

#[test]
fn http() {
    let url = format!("{}/repo", json_server());
    let out = run_ok(&["examples/http.lks", &url]);
    assert_eq!(out, format!("200 from {url}\nType: application/json\nKeys: name, stars\nDownloaded 28 bytes\n"));
    let output = lks(&["examples/http.lks", "http://127.0.0.1:1/"], None);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("No answer: can't reach"));
}

#[test]
fn html() {
    let out = run_ok(&["examples/html.lks"]);
    assert_eq!(
        out,
        "The Lake Shop\nToday's specials\nGreen tea: 3.50 -> /tea\nCake & cream: 4.20 -> /cake\nApple pie: 5.00 (sold out) -> /pie\n\
         Available: Green tea, Cake & cream\n{\"name\": \"The Lake Shop\", \"rating\": 4.8}\nOpen every day\n&lt;b&gt;Tom &amp; Jerry&lt;/b&gt;\n"
    );
}

#[test]
fn nulls() {
    let out = run_ok(&["examples/nulls.lks"]);
    assert_eq!(out, "Tea: 11 left after this cup\nCake: 3 left\nFirst: CAKE\nNo pie: `$stock['pie']` is null\nNo muffins\nAny tea? true\nScones: 0\n");
}

#[test]
fn dates() {
    let out = run_ok(&["examples/dates.lks"]);
    assert_eq!(
        out,
        "Thursday 24 December 2026, 18:30\nDay 4 of the week, at 18:30\n  America/Lima: Thu 12:30 (-05:00)\n  Asia/Tokyo: Fri 02:30 (+09:00)\n  UTC: Thu 17:30 (Z)\n\
         2026-12-20T23:59:00Z\n2026-12-24T18:30:00+01:00\nThe deadline comes first\n['2026-01-01', '2026-12-20', '2026-12-24']\n3d17h31m from the deadline to the meeting, 90 hours\n\
         2027-03-03T18:30:00+01:00\n2026-02-28\n20:30\n\
         Not a date: '2026-02-30' isn't a date in ISO 8601, like 2026-11-22 or 2026-11-22T10:00:00Z: parsed date is not valid: parameter 'day' for `2026-02` is invalid, must be in range `1..=28`\n"
    );
}

#[test]
fn terminal() {
    let output = lks(&["examples/terminal.lks"], Some("Ann\n\ntea\ny\n"));
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "Welcome to the Lake Café\nName   Ann\nDrink  tea\nSize   medium\nPrice  3.20\nEnjoy!\n"
    );
    let output = lks(&["examples/terminal.lks"], Some("\n"));
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("ValueError: write a name, please"));
}

#[test]
fn fullscreen() {
    // Without a terminal it says so: on one, it was tried in a pseudo-terminal
    let out = run_ok(&["examples/fullscreen.lks"]);
    assert_eq!(out, "fullscreen.lks needs a terminal: run it as `lks examples/fullscreen.lks`\n");
}

#[test]
fn testing() {
    let out = run_ok(&["--test", "examples/testing.lks"]);
    assert!(out.starts_with("          ok testSlug\n"), "{out}");
    assert!(out.contains("          ok testAssertNarrows\n"), "{out}");
    assert!(out.contains("ok testSlugWithoutAccents\n") && out.contains("ok testNotesInATemporaryFolder\n"), "{out}");
    assert!(out.contains("Finished 8 passed, 0 failed in "), "{out}");
    let out = run_ok(&["--test", "examples/testing.lks", "Average"]);
    assert!(out.contains("ok testAverage\n") && out.contains("ok testAverageOfNothing\n") && out.contains("2 passed, 0 failed"), "{out}");

    // A test that fails
    let dir = std::env::temp_dir().join(format!("lks-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("fails.lks");
    std::fs::write(&file, "void testOk() {}\nvoid testBad() {\n    outln('looking');\n    assert 'a'.upper() == 'b';\n}\n").unwrap();
    let output = lks(&["--color", "never", "--test", &file.display().to_string()], None);
    assert_eq!(output.status.code(), Some(1));
    let out = String::from_utf8_lossy(&output.stdout);
    let expected = format!(
        "          ok testOk\n        FAIL testBad\n             {}:4:5: assert failed: 'a'.upper() == 'b'\n               left:  'A'\n               right: 'b'\n             It printed:\n               looking\n",
        file.display()
    );
    assert!(out.starts_with(&expected), "{out}");
    assert!(out.contains("Finished 1 passed, 1 failed in "), "{out}");
    // A file that can't run, and too many arguments
    std::fs::write(&file, "void testA() {\n    number $n = 'x';\n}\n").unwrap();
    let output = lks(&["--test", &file.display().to_string()], None);
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("`$n` is a number"));
    assert_eq!(lks(&["--test", &file.display().to_string(), "a", "b"], None).status.code(), Some(2));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn templates() {
    let out = run_ok(&["examples/templates/templates.lks"]);
    assert!(out.starts_with("# PRICES\n1. Tea\n2. Coffee <decaf> (expensive)\n3. Cake\nTotal: 14.5 €, 3 products\n"), "{out}");
    assert!(out.contains("<ul>\n  <li>Tea: 3 € <em>cheap</em></li>\n  <li>Coffee &lt;decaf&gt;: 7.5 €</li>\n"), "{out}");
    assert!(out.contains("<footer><a href=\"/about\">About</a></footer>\n"), "{out}");
    assert!(out.ends_with("line 2: `$missing` isn't declared\n"), "{out}");
}

#[test]
fn greet() {
    assert_eq!(run_ok(&["examples/greet.lks", "ana", "bo"]), "Hello, Ana!\nHello, Bo!\n");
    let output = lks(&["examples/greet.lks"], None);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "usage: greet.lks <name>...\n");
}

#[test]
fn todo() {
    assert_eq!(
        run_ok(&["examples/todo.lks", "add", "write the docs", "--priority", "high", "-t", "docs"]),
        "Added 'write the docs' with high priority [docs]\n"
    );
    assert_eq!(run_ok(&["examples/todo.lks", "list", "--done", "-n", "3"]), "Showing up to 3 done tasks\n");
    let help = run_ok(&["examples/todo.lks", "add", "--help"]);
    assert!(help.contains("-p, --priority <value>  How soon it must be done (low, normal, high) (default: normal)"), "{help}");
    let output = lks(&["examples/todo.lks", "add", "x", "-p", "soon"], None);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("`--priority` must be one of low, normal, high, not `soon`"), "{stderr}");
    assert!(stderr.contains("Usage: todo.lks add [options] <task>"), "{stderr}");
}

#[test]
fn timer() {
    assert_eq!(run_ok(&["examples/timer.lks", "1h1m5s", "-e", "20m", "--message", "Done"]), "1h1m5s left\n41m5s left\n21m5s left\n1m5s left\nDone\n");
    let help = run_ok(&["examples/timer.lks", "--help"]);
    assert!(help.contains("-e, --every <duration>  How often to say what's left (default: 10s)"), "{help}");
    // What `from` throws, and every message of `validate()` at once
    for (args, error) in [
        (&["examples/timer.lks", "5x"][..], "`<length>`: `5x` isn't a length of time, like `90s`, `5m` or `1h30m`"),
        (&["examples/timer.lks", "25h", "--every", "26h"][..], "`--every 26h` is longer than the timer, 25h\na timer lasts a day at most\n"),
    ] {
        let output = lks(args, None);
        assert_eq!(output.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(error) && stderr.contains("Usage: timer.lks [options] <length>"), "{stderr}");
    }
}

#[test]
fn bytes() {
    let out = run_ok(&["examples/bytes.lks"]);
    assert_eq!(out, "<bytes 8 bytes>: 89504e470d0a1a0a\n'héllo' is 6 bytes, and starts with 104\nhéllo\naGVsbG8=\nhello\nLKS\nRead 10 bytes, a PNG: true\n");
}

#[test]
fn archive() {
    let out = run_ok(&["examples/archive.lks"]);
    assert_eq!(out, "my-notes: folder\nmy-notes/ideas.txt: 7 bytes\nmy-notes/todo.txt: 9 bytes\nREADME.txt: 16 bytes\nNotes, backed up\nbuy milk\n");
}

#[test]
fn random() {
    let out = run_ok(&["examples/random.lks"]);
    assert_eq!(out, "Dice: 1 and 4\nCoin: tails\nWinner: Bo\nOrder: [1, 4, 2, 3, 5]\nChance: 91%\nID: 36 characters, version 4\nSaved and restored: true\nSame level: true\n");
}

#[test]
fn dirs() {
    let out = run_ok(&["examples/dirs.lks"]);
    let downloads = if out.ends_with("Downloads: found\n") { "found" } else { "none" };
    assert_eq!(out, format!("Settings in notes/settings.json, there yet: false\nRun 1: light\nRun 2: dark\nRun 3: dark\nDownloads: {downloads}\n"));
}

#[test]
fn toml() {
    let out = run_ok(&["examples/toml.lks"]);
    assert_eq!(out, "My site\n8080\nMy site on localhost:8080, tagged ['blog', 'notes']\ntitle = \"My site\"\ntags = [\"blog\", \"notes\"]\n\n[server]\nhost = \"localhost\"\nport = 9090\n9090\n`$.server.host` is `null`, which TOML can't have\n");
}

#[test]
fn crypto() {
    let out = run_ok(&["examples/crypto.lks"]);
    assert_eq!(out, "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824\n16\ntrue\n[true, false]\n[43, 16, false]\nthe plans\nthese bytes can't be opened: the key is another one, or they were changed after they were sealed\n[true, true, false]\n");
}

#[test]
fn dotenv() {
    let out = run_ok(&["examples/dotenv.lks"]);
    assert_eq!(out, "https://example.com/api\nAna López\nHello\nthere\nvim\n['API_URL', 'NAME', 'GREETING', 'EDITOR']\n");
}

#[test]
fn platform() {
    let out = run_ok(&["examples/platform.lks"]);
    assert!(out.starts_with("Running on ") && out.contains("files open with"), "{out}");
}

#[test]
fn wordcount() {
    let output = lks(&["examples/wordcount.lks", "2"], Some("the cat, the dog. The end"));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "6 words, 4 different\n    3  the\n    1  cat\n");
}

#[test]
fn backup() {
    let base = std::env::temp_dir().join(format!("lks-example-backup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (project, backups) = (base.join("project"), base.join("backups"));
    std::fs::create_dir_all(project.join("cache")).unwrap();
    std::fs::create_dir_all(&backups).unwrap();
    std::fs::write(project.join("notes file.txt"), "hi").unwrap();
    std::fs::write(project.join("junk.tmp"), "x").unwrap();
    std::fs::write(backups.join("backup.json"), r#"{"keep": 1, "exclude": ["*.tmp"]}"#).unwrap();

    let (p, b) = (project.display().to_string(), backups.display().to_string());
    let out = run_ok(&["examples/backup/backup.lks", &p, &b]);
    assert!(out.contains("Backing up 1 file"), "{out}");
    let archives: Vec<String> = std::fs::read_dir(&backups)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tar.gz"))
        .collect();
    assert_eq!(archives.len(), 1);
    let listing = Command::new("tar").arg("-tzf").arg(backups.join(&archives[0])).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&listing.stdout), "notes file.txt\n");

    let output = lks(&["examples/backup/backup.lks"], None);
    assert_eq!(output.status.code(), Some(2));
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn type_errors_stop_the_script_before_it_starts() {
    let dir = std::env::temp_dir().join(format!("lks-example-types-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("broken.lks");
    std::fs::write(&script, "outln('started');\nlet $total = 0;\n$total = 'none';\n").unwrap();
    let path = script.display().to_string();
    let output = lks(&[&path], None);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "", "nothing ran");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(stderr.contains("error: `$total` is a number, so it can't hold a string"), "{stderr}");
    assert!(stderr.contains("3 | $total = 'none';"), "{stderr}");
    assert!(stderr.contains("  |          ^^^^^^"), "{stderr}");
    // Without the check it starts, and fails only when the line runs
    let output = lks(&["--no-type-check", &path], None);
    assert_eq!(String::from_utf8_lossy(&output.stdout), "started\n");
    std::fs::remove_dir_all(&dir).unwrap();
}
