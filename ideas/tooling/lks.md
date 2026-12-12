# lks

The interpreter. It runs one script, code given on the command line, or a prompt:

```
lks [options] <script> [arguments for the script...]
lks [options] -e <code> [arguments for the code...]
lks [options]
```

- The options of `lks` go before the script. The first argument that isn't an option is the script, and every argument after it is passed to the script as it is, even if it looks like an option of `lks` *(i.e. in `lks deploy.lks --help`, `--help` belongs to `deploy.lks`)*.
- `--` ends the options: the next argument is the script, even if it starts with `-`.
- **A script ending in `.lkb` is a bundle** made by `ferry bundle`, run with the modules and the resources inside it *(see [bundles.md](bundles.md))*.
- The exit code is the script's *(see [general.md](../stdlib/general.md))*. A wrong command line for `lks` itself exits with code `2`.

## Options

| Option | Meaning |
|--------|---------|
| `--module-path <folders>` | More folders where `use` looks for modules, separated by `:`, after the script's folder and before `LKS_PATH`. It's what the commands installed by [ferry](ferry.md) use |
| `--color <when>` | When errors and the help have colors: `auto` (on a terminal, the default), `always` or `never` *(see [diagnostics.md](diagnostics.md#colors))* |
| `--test` | Runs the tests of the script, its functions named `test...`, instead of the script *(see [testing.md](testing.md))* |
| `--resources <folder>` | Where `std/resources` reads the files of a script outside a project, instead of the folder `resources/` next to it *(see [bundles.md](bundles.md))* |
| `--name <name>` | The name of the command for the `Usage:` line of `--help`, instead of the name of the script's path *(i.e. `--name cinder`)*. `ferry run` and the commands `ferry install` writes pass it, since the person typed `cinder`, not `cinder.lks` *(see Parsing in [cli.md](../language/cli.md))* |
| `--no-type-check` | Runs the script without checking its types first, for scripts that were already checked. Since types never change what the code does, it behaves the same |
| `--check` | Checks the script without running it *(see [Checking without running](#checking-without-running))* |
| `--message-format <format>` | How errors are written on stderr: `text` (the default) or `json`, one object per line, for tools and agents *(see Errors as JSON in [diagnostics.md](diagnostics.md))* |
| `-e`, `--eval <code>` | Runs the code instead of a script, checked like one, with its last `;` left out if wanted *(i.e. `lks -e 'outln(1.5.round())'`)*. Every argument after it goes to the code. `use` looks in the current folder. Phase 14 |
| `-h`, `--help` | Shows the help |
| `-V`, `--version` | Shows the version |
| `--tokens` | For debugging `lks`: prints the tokens of the script instead of running it |
| `--ast` | For debugging `lks`: prints the syntax tree of the script instead of running it |
| `--bytecode` | For debugging `lks`: prints the bytecode of the script instead of running it. It changes between versions |

## Checking without running

*In phase 13, see [roadmap.md](../roadmap.md).* `lks --check script.lks` checks the syntax and types of a script and the modules it uses without running it, and says nothing when there's no error, like `ferry check` for a project. A script's whole job is often to delete files or run commands, so checking it shouldn't need running it.

- The exit code is `0` with no error and `1` with any. Like running, it shows every type error, or the first syntax error *(see Every error at once in [lsp.md](lsp.md))*.
- Unlike running, it also shows the warnings, before the errors: names never used and code that never runs, in the script and the modules it uses *(see Warnings in [diagnostics.md](diagnostics.md))*. They never change the exit code.
- A file that the modules it uses load back *(i.e. a class's file, whose classes use it)* is checked as that module *(see Rules in [modules.md](../language/modules.md))*.
- It takes only the script: arguments after it, `--test` or `--no-type-check` with it, or a bundle *(which `ferry bundle` checked)* are a wrong command line, code `2`.
- With `--message-format json` the error is JSON *(see Errors as JSON in [diagnostics.md](diagnostics.md))*.

## Interactive

*Phase 14, built first in it *(see [roadmap.md](../roadmap.md))*. Only the mode for each line of stdin is still to come.*

Like Ruby's irb, to try the language and the standard library without a file:

- **`lks` without a script opens a prompt.** Each line runs as soon as it's entered, and its variables, functions and `use` lines stay for the next ones. A line that gives a value shows it with its type *(i.e. `[1, 2] : list<number>`)*.
- **It colors the code while it's typed**, with the same highlighting of Lakescript as the code blocks of `ferry doc`: one highlighter in the `lakescript` crate, built on its own lexer, which gives ANSI colors here and HTML for `ferry doc` *(decided 2026-12-12)*, and **completes it** with the completion of `lks-lsp`: methods after `.`, members after `::`, the variables there are. Everything typed so far is one script for them.
- **Declaring again replaces**, like jshell and Python: after `let $x = 1;`, `let $x = 'a';` makes a new `$x`, also with another type, and the same for a function, a class and a `const`. A `use` of a module already imported is accepted. Only at the prompt: a script still can't declare a name twice *(decided 2026-12-12)*.
- **`$_` is the last value shown**, like irb's `_` *(i.e. `[1, 2]` then `$_.len()`)*, with its type. A line that gives nothing *(a declaration, `outln(...)`)* leaves it as it was *(decided 2026-12-12)*.
- **A line that isn't finished asks for another one** *(i.e. after an open `{`, or a `(` that isn't closed)*, instead of an error.
- History, kept between sessions, and the keys of a line editor. A crate does it *(i.e. `reedline`, MIT, the one of Nushell)*.
- **`lks -e '...'`** runs one line from the shell *(i.e. `lks -e 'outln(1.5.round())'`)*, checked like a script.
- Later, maybe: a mode that runs the code once for each line of stdin, like `perl -ne`.

How it's built:

- **The prompt** is `lks> `, and `...> ` for the lines after the first of one entry. A value is shown as it is inside a list, with its type after it *(i.e. `'ab' : string`, `{ 'k' => [1.5] } : map<string, list<number>>`)*; an object that implements `IPrintable` by its `toString()`. A line that gives nothing *(`void`, a declaration)* shows nothing.
- **The last `;` can be left out**, at the prompt and in `lks -e`: one is added when the code doesn't end in `;` or `}`. A line that starts with `{` and isn't a block is a map *(i.e. `{'a' => 1}`)*.
- **Errors** show the line, named `input` *(i.e. `--> input:1:1`)*, and the prompt goes on. Warnings aren't shown: every `let` would be "never used". A line with an error changes nothing: what it declared before the error is back as it was. `exit()` ends `lks` with its code.
- **Unfinished** is a `(`, `[` or `{` not closed, a `"""` string, a `/*` comment, or the `{` of an f-string: Enter adds a line. A string with `'` or `"` not closed is an error, since it can't go on to the next line.
- **Tab** completes like the editor does: members after `.`, `::` and `@`, the variables after `$`, and names and keywords. The prompt's own engine answers, with what the lines before declared and their types, on a copy of its state, so asking changes nothing.
- **Keys**: those of reedline's Emacs mode. Ctrl+C clears the line, Ctrl+D ends `lks`, and Ctrl+C while a line runs throws `Interrupted` in it *(see [errors.md](../language/errors.md))*.
- **History** is kept in the state folder of `lks`, `~/.local/state/lks/history` *(`$XDG_STATE_HOME/lks`, or `%LOCALAPPDATA%\lks\state` on Windows)*, like `dirs::App('lks').state()` gives, 1000 entries. An entry of several lines is one.
- **`use`** looks in the folder `lks` is opened in, like a script's folder, and in `--module-path` and `LKS_PATH`.
- **When stdin isn't a terminal** *(i.e. `lks < lines.lks`, `echo '1 + 2' | lks`)*, there's no prompt, editor or colors: each entry is read from the lines, with the same rules, and values go to stdout.
- **Colors** come from `lakescript::highlight`, built on the lexer, with the terminal's 16 colors so its theme decides them: keywords magenta, types and modules cyan, variables yellow, called functions blue, strings green, numbers, `true`, `false`, `null` and names in capitals red, comments grey. Code the lexer can't read yet *(a string not closed)* is colored by how it starts.
- **For a program that embeds Lakescript**: `Engine::run_interactive(line)` runs a line with these rules and gives the value and its type as a `Shown`, and `Engine::complete_interactive(line, offset)` what can be written. `lakescript::unfinished()` and `with_semicolon()` are the rules above.

## Environment variables

| Variable | Meaning |
|----------|---------|
| `NO_COLOR`, `CLICOLOR_FORCE` | Turn colors off, or on when the output isn't a terminal, with `--color auto` |
| `LKS_PATH` | Extra folders where `use` looks for modules, separated by `:` *(see the module path in [modules.md](../language/modules.md))* |
