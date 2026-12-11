#!/usr/bin/env python3
"""Generates the signatures the type checker knows for the built-in methods
and the standard library, from the tables in ideas/stdlib. The docs are the
source of truth, so the checker and the docs never disagree.

    python3 tools/docs/prelude.py            # writes crates/lakescript/src/checker/prelude.txt
    python3 tools/docs/prelude.py out.txt    # writes out.txt

Run it after changing a signature in the docs: a test of lakescript says when
prelude.txt is out of date.
"""
import re, sys
from pathlib import Path

repo = Path(__file__).resolve().parent.parent.parent
stdlib = repo / 'ideas' / 'stdlib'
out = Path(sys.argv[1]) if len(sys.argv) > 1 else repo / 'crates' / 'lakescript' / 'src' / 'checker' / 'prelude.txt'

# The type each file describes, with the names of its type parameters
TYPES = {
    'any': 'any', 'string': 'string', 'number': 'number', 'bool': 'bool',
    'regex': 'regex', 'bytes': 'bytes', 'range': 'range', 'command': 'command', 'list': 'list<T>', 'map': 'map<K, V>',
}
# The modules written in Rust, by their file. The ones written in Lakescript
# (i.e. std/http) get their types from their own code
MODULES = {'general': 'general', 'bytes': 'std/bytes', 'path': 'std/path', 'env': 'std/env', 'io': 'std/io',
           'resources': 'std/resources', 'format/json': 'std/format/json', 'format/csv': 'std/format/csv', 'format/toml': 'std/format/toml', 'crypto/hash': 'std/crypto/hash', 'crypto/random': 'std/crypto/random', 'crypto/seal': 'std/crypto/seal', 'crypto/password': 'std/crypto/password',
           'template': 'std/template', 'test': 'std/test'}

# Types described outside ideas/stdlib, and the Rust parts of the modules
# written in Lakescript, which aren't documented since scripts never use them
EXTRA = '''
module std/html/native
any parse(string $text);
list<any> select(any $node, string $css);
any first(any $node, string $css);
string tag(any $node);
string text(any $node);
?string attr(any $node, string $name);
map<string, string> attrs(any $node);
string html(any $node);
string outerHtml(any $node);
list<any> children(any $node);
any parent(any $node);
string escape(string $text);
string unescape(string $text);

module std/http/native
map<string, any> send(string $method, string $url, any $body, map<string, string> $headers, ?number $timeout, ?string $path);

module std/archive/native
list<list<any>> entries(string $path);
string read(string $path, string $name);
bytes readBytes(string $path, string $name);
void extract(string $path, string $dir);
void format(string $path);
void check(string $path);
void write(string $path, list<list<any>> $added);

module std/tooling/ferry/native
list<any> project(string $from);

module std/dirs/native
?string base(string $kind);
string app(string $kind, string $name);
?string user(string $kind);

module std/random/native
any generator(?number $seed);
number number(any $generator);
number between(any $generator, number $min, number $max);
bool bool(any $generator);
string uuid();
void seed(any $generator, number $seed);
string state(any $generator);
void restore(any $generator, string $state);

module std/process/native
list<string> args();
?string scriptPath();
string cwd();
void chdir(string $path);
number pid();
string platform();
void sleep(number $seconds);
?string which(string $name);
command shell(string $script);
command command(string $program, ...string $args);

module std/time/native
number now();
number clock();
number plus(number $millis, string $zone, number $years, number $months, number $weeks, number $days);
list<number> fields(number $millis, string $zone);
string format(number $millis, string $zone, ?string $format);
number of(number $year, number $month, number $day, number $hour, number $minute, number $second, number $millisecond, string $zone);
list<any> parse(string $text, ?string $format, string $zone);
string zone(string $name);
string localZone();
list<string> zones();

module std/terminal/native
string style(string $text, list<string> $styles);
string strip(string $text);
number visibleWidth(string $text);
bool interactive();
list<number> size();
?string readKey(?number $timeout);
bool enterFullScreen();
void leaveFullScreen();
void moveTo(number $x, number $y);
void clearLine();
void clear();
string ask(string $question, ?string $default);
void problem(string $text);
string password(string $question);
bool confirm(string $question, ?bool $default);
string choose(string $question, list<string> $options);
list<string> chooseMany(string $question, list<string> $options);
void drawProgress(?number $total, string $label, number $done, bool $finish);
?string filter(string $question, list<string> $items);
void pager(string $text);
void table(list<any> $rows, ?list<string> $header);
string edit(string $text);

type result<T, E>
bool isOk();
bool isError();
T orElse(T $default);
T orElseGet(() -> T $fn);
result<U, E> map((T) -> U $fn);
?T orNull();
T throw();
?E error();

type exception
string message();
string typeName();
number line();
list<string> trace();
'''


def cells(line):
    line = line.strip().replace('\\|', '\x01')
    return [c.strip().replace('\x01', '|') for c in line.strip('|').split('|')]


def doc_line(text):
    """A description of a table, as one line of Markdown: links keep their text,
    since they point into the notes."""
    return re.sub(r'\[([^\]]+)\]\([^)]*\)', r'\1', text).strip()


def members(path):
    """The signatures in the Method/Function/Constant tables of a file."""
    lines = path.read_text().splitlines()
    result = []
    i = 0
    while i < len(lines):
        row = lines[i].strip()
        if row.startswith('|') and cells(row)[0] in ('Method', 'Function', 'Constant'):
            constant = cells(row)[0] == 'Constant'
            i += 2
            while i < len(lines) and lines[i].strip().startswith('|'):
                c = cells(lines[i])
                member, returns = c[0].strip('`'), c[1].strip('`')
                about = doc_line(c[2]) if len(c) > 2 else ''
                # `.as()`, `.is()` and `.into()` take a type, and the checker handles them
                # itself: only their description, under `#= name`
                if member.startswith(('as(', 'is(', 'into(')):
                    if about:
                        result.append(f'/// {about}')
                        result.append(f'#= {member.split("(")[0]}')
                    i += 1
                    continue
                # The description, for hover *(see ideas/tooling/lsp.md)*
                if about:
                    result.append(f'/// {about}')
                if constant:
                    result.append(f'const {returns} {member};')
                else:
                    result.append(f'{returns} {member};')
                i += 1
            continue
        i += 1
    return result


def main():
    parts = ['# Generated by tools/docs/prelude.py from ideas/stdlib. Don\'t edit it by hand.']
    for name, header in TYPES.items():
        parts.append(f'\ntype {header}')
        parts.extend(members(stdlib / 'types' / f'{name}.md'))
    for name, header in MODULES.items():
        parts.append(f'\nmodule {header}')
        parts.extend(members(stdlib / f'{name}.md'))
    # std/fs is written in Lakescript over std/fs/native when there are dates,
    # for `modified()`, and is only Rust without them, where it gives seconds
    fs = members(stdlib / 'fs.md')
    plain = [s.replace('time::Date modified(', 'number modified(') for s in fs]
    parts.append('\nmodule std/fs')
    parts.extend(plain)
    parts.append('\nmodule std/fs/native')
    parts.extend(plain + ['number modifiedMillis(string $path);'])
    parts.append(EXTRA.rstrip())
    text = '\n'.join(parts) + '\n'
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(text)
    count = sum(1 for l in text.splitlines() if l.endswith(';'))
    print(f'{out}: {count} signatures')


main()
