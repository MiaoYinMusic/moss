#!/usr/bin/env python3
"""Check that each text of the interface is marked in the code and is in every language file.

It reads the modules of a released Moss, so no tests and no tools for developers. What a language
file can have wrong in itself, such as the order or a lost value, ends the build instead.
"""
import json
import os
import re
import runpy
import shutil
import sys
import tempfile
from pathlib import Path

LANGUAGES = Path('crates/ui-kit/languages')
# Their texts are marked with t! or n!.
WINDOW = [Path('crates/app/src'), Path('crates/ui-kit/src')]
# These know no languages, and the window looks up what they say. So a translation is enough.
BELOW = [Path('crates') / name / 'src' for name in (
    'audio-engine', 'effects', 'instruments', 'media-files', 'midi-input', 'plugin-host',
    'project-model', 'project-session', 'sharing', 'sharing-network', 'sound-kit', 'voice-chat')]
# These have no texts for people. What crates/actions says is only for agents.
WITHOUT = [Path('crates') / name / 'src' for name in ('actions', 'test-support', 'time-stretch')]
NEVER = Path('scripts/words-never.txt')
# What macOS asks in the name of Moss. scripts/app-languages.py puts the translations into the app.
PACKAGE = Path('scripts/bundle.sh')
QUESTION = re.compile(r'<key>\w+UsageDescription</key><string>([^<]+)')

TOKEN = re.compile(r'''
    (?P<gap>\s+|//[^\n]*)
  | (?P<comment>/\*)
  | (?P<raw>[bc]?r(?P<signs>\#*)"(?P<inside>.*?)"(?P=signs))
  | (?P<text>[bc]?"(?:[^"\\]|\\.)*")
  | (?P<char>'(?:[^'\\]|\\(?:u\{[^}]*\}|x..|.))')
  | (?P<name>'?\w+)
  | (?P<sign>=>|->|==|!=|::|.)
''', re.X | re.S)
# What moss_project_session::computer!() is in a text: “Mac”, or “computer” on Linux.
COMPUTER = '{computer}'
WORDING = 'crates/project-session/src/wording.rs'
COMPUTERS = [('computer', word, '') for word in ('Mac', 'computer', 'Computer')]
ESCAPE = re.compile(r'\\(?:\n\s*|u\{([^}]*)\}|x(..)|(.))', re.S)
PUB = r'(pub(\([^)]*\))?\s+)?'
ITEM = re.compile(PUB + r'((async|const|unsafe|extern(\s+"C")?)\s+)*'
                  r'(fn|impl|struct|enum|trait|mod)\b')
LINE = re.compile(PUB + r'(let|use|const|static|type)\b')
# A released Moss has none of these.
FEATURES = {'capture', 'drive', 'offscreen', 'test-relay'}

# What these get is not for people, however deep it stands in there.
SILENT = {f'{name}!' for name in (
    'assert assert_eq assert_ne concat debug_assert debug_assert_eq eprint eprintln include_bytes '
    'include_str json matches option_env panic print println todo unreachable').split()}
# The same, but not for the blocks in there.
QUIET = {'Command::new', 'KeyBinding::new', *(
    'arg args contains debug_selector ends_with env expect find group_hover id join '
    'key_context predicate replace replacen rsplit_once split split_once starts_with strip_prefix '
    'strip_suffix trim_end_matches trim_start_matches var var_os').split()}
# Nobody writes these for people: ids and paths, constants, options and addresses, keys, names in
# code, endings of files, lines of a settings file. Moss has the same name everywhere.
WORD = re.compile(r'''
    [a-z0-9_]+([-.:/_][a-z0-9_{}]*)* | [A-Z0-9]+_[A-Z0-9_]+ | (--|/|https?:)\S+
  | ((cmd|ctrl|alt|shift)-)+\S | [a-z]+[A-Z]\w* | ([A-Z][a-z]+){2,} | \{\w*\}[._]\w+
  | [a-z_-]+(\.\S+)?\ =\ .* | Moss
''', re.X)
# words::say looks for no pattern with fewer letters beside its values, unless it has a context.
# The second number is for one with several values, if one of them is a text of Moss itself.
LETTERS, LETTERS_BEFORE_TEXT = 6, 3
TEXTS = {'error', 'label', 'reason', 'why'}
# What somebody has done. Moss puts a name in front of it, or “You”, which changes the verb.
DONE = re.compile(r'(has|uses|moved)(?= )')
AFTER_YOU = {'has': 'have', 'uses': 'use', 'moved': 'moved'}
# What the system and the standard library of Rust say about files and connections stands in no
# code of Moss. A test of crates/ui-kit asks them for it.
SYSTEM = re.compile(r'.+ \(os error \{n\}\)|invalid data|timed out|uncategorized error'
                    r'|unexpected end of file')
# A thing in the middle of a sentence, as Editor::describe says it. It is a value there, and an
# entry without the context of the value leaves it in English.
THING = re.compile(r'the( (?!(is|are|has|have|cannot|needs)\b)[\w-]+){1,3}')
# What stands between names in the window.
GLUE = re.compile(r',\s|\s\w+\s')


def place(path, source, at):
    return f'{path}:{source.count(chr(10), 0, at) + 1}'


def plain(text):
    """Without escapes, which a language file has like Rust."""
    def one(found):
        code = found[1] or found[2]
        if code:
            return chr(int(code.replace('_', ''), 16))
        return {'n': '\n', 't': '\t', 'r': '\r', '0': '\0'}.get(found[3], found[3] or '')
    return ESCAPE.sub(one, text)


def lex(path, source):
    """All tokens as (kind, value, position). The value of a text is what it says."""
    tokens, at = [], 0
    while at < len(source):
        found = TOKEN.match(source, at)
        kind, value = found.lastgroup, found[0]
        if kind == 'comment':
            depth = 0
            for edge in re.compile(r'/\*|\*/').finditer(source, at):
                depth += 1 if edge[0] == '/*' else -1
                if not depth:
                    break
            at = edge.end()
            continue
        if value == '"':
            sys.exit(f'{place(path, source, at)}: check-words.py cannot read this')
        if kind in ('raw', 'text'):
            # Bytes and texts for C are not for people.
            kind = 'bytes' if value[0] in 'bc' else 'text'
            value = found['inside'] or '' if found['raw'] else plain(value[1:-1])
        if kind != 'gap':
            tokens.append((kind, value, at))
        at = found.end()
    return tokens


def joined(tokens):
    """With each concat! that has a computer! as the one text that it is."""
    found, i = [], 0
    while i < len(tokens):
        if tokens[i][1] == 'concat' and [it[1] for it in tokens[i + 1:i + 3]] == ['!', '(']:
            end = closing(tokens, i + 2)
            pieces = []
            for part in parts(tokens[i + 3:end]):
                words = [value for _, value, _ in part]
                if [kind for kind, _, _ in part] == ['text']:
                    pieces += words
                elif '!' in words and words[words.index('!') - 1] == 'computer':
                    pieces.append(COMPUTER)
                else:
                    pieces = []
                    break
            if COMPUTER in pieces:
                found.append(('text', ''.join(pieces), tokens[i][2]))
                i = end + 1
                continue
        found.append(tokens[i])
        i += 1
    return found


def depth_of(token):
    """How many brackets are open after it, compared with before."""
    kind, value, _ = token
    return 0 if kind != 'sign' else 1 if value in '([{' else -1 if value in ')]}' else 0


def closing(tokens, i):
    depth = 0
    for j in range(i, len(tokens)):
        depth += depth_of(tokens[j])
        if not depth:
            return j
    sys.exit(f'check-words.py finds no end of {tokens[i]}')


def parts(tokens):
    """What stands between the commas."""
    found, depth = [[]], 0
    for token in tokens:
        depth += depth_of(token)
        if token[:2] == ('sign', ',') and not depth:
            found.append([])
        else:
            found[-1].append(token)
    return [part for part in found if part]


def is_released(condition):
    """Whether what #[cfg(…)] is in front of can be in a released Moss on some system."""
    name = condition[0][1]
    if name in ('all', 'any', 'not'):
        inside = [is_released(part) for part in parts(condition[2:-1])]
        return {'all': all(inside), 'any': any(inside), 'not': True}[name]
    return name != 'test' and not (name == 'feature' and condition[2][1] in FEATURES)


def end_of_item(source, tokens, i):
    """Behind the item, statement, field or arm that begins here."""
    at = tokens[i][2]
    is_item = ITEM.match(source, at)
    is_line = not is_item and LINE.match(source, at)
    while i < len(tokens) and depth_of(tokens[i]) >= 0:
        _, value, _ = tokens[i]
        if depth_of(tokens[i]):
            i = closing(tokens, i)
            if value == '{' and not is_line:
                return i + 1
        elif value == ';' or value == ',' and not (is_item or is_line):
            return i + 1
        i += 1
    return i


def read(path, is_root):
    """The source, its tokens without attributes and what they leave out, and its modules."""
    source = path.read_text(encoding='utf8')
    tokens = lex(path, source)
    folder = path.parent if is_root or path.name == 'mod.rs' else path.parent / path.stem
    kept, modules, paths = [], [], []
    i = 0
    while i < len(tokens):
        if tokens[i][1] == '#' and '[' in (tokens[i + 1][1], tokens[i + 2][1]):
            start = i + 1 if tokens[i + 1][1] == '[' else i + 2
            i = closing(tokens, start) + 1
            name, *inside = tokens[start + 1:i - 1]
            is_test = 'test' in (name[1], *(value for _, value, _ in inside[1:2]))
            if is_test or name[1] == 'cfg' and not is_released(inside[1:-1]):
                while tokens[i][1] == '#':
                    i = closing(tokens, i + 1) + 1
                i = end_of_item(source, tokens, i)
            else:
                paths += [(name[1], value[1]) for word, _, value
                          in zip([name, *inside], inside, inside[1:]) if word[1] == 'path']
            continue
        if tokens[i][1] == 'mod' and tokens[i + 2][1] == ';':
            modules += [(path.parent / file, True) for _, file in paths]
            if 'path' not in [attribute for attribute, _ in paths]:
                name = tokens[i + 1][1]
                beside = folder / f'{name}.rs'
                modules.append((beside if beside.is_file() else folder / name / 'mod.rs', False))
        if tokens[i][1] in ('mod', ';'):
            paths = []
        kept.append(tokens[i])
        i += 1
    return source, joined(kept), modules


def crate(folder):
    """The source and the tokens of each file."""
    files = {}
    # A crate without the usual file has moved, and nobody would notice.
    names = [name for name in ('lib.rs', 'main.rs') if (folder / name).is_file()] or ['lib.rs']
    wanted = [(folder / name, True) for name in names]
    while wanted:
        path, is_root = wanted.pop()
        path = Path(os.path.normpath(path))
        if path not in files:
            source, tokens, modules = read(path, is_root)
            files[path] = source, tokens
            wanted += modules
    return files


def called(tokens, i):
    """What the bracket belongs to, such as format!, child, Command::new or command::<>."""
    if i and tokens[i - 1][:2] == ('sign', '!'):
        return tokens[i - 2][1] + '!'
    if not i or tokens[i][1] != '(':
        return ''
    kinds, words = zip(*((kind, value) for kind, value, _ in tokens[max(i - 3, 0):i]))
    if words[-1] == '>':
        depth = 0
        while i > 3 and tokens[i - 1][1] not in ('(', ')', ';', '{', '}'):
            i -= 1
            depth += (tokens[i][1] == '>') - (tokens[i][1] == '<')
            if not depth:
                return tokens[i - 2][1] + '::<>' if tokens[i - 1][1] == '::' else ''
        return ''
    if kinds[-1] != 'name':
        return ''
    return ''.join(words) if words[1:-1] == ('::',) and kinds[0] == 'name' else words[-1]


def values(text):
    return re.findall(r'\{([^{}]*)\}', text)


def without_names(text):
    return re.sub(r'\{[^{}]*\}', '{}', text)


def looked_up(tokens, i):
    """Of a t! with this bracket: its key as (context, text, text for many), the names of its
    values and the positions of the texts."""
    first, *rest = parts(tokens[i + 1:closing(tokens, i)])
    names = [part[0][1] for part in rest]
    if [kind for kind, _, _ in first] == ['text']:
        return ('', first[0][1], ''), names, [first[0][2]]
    if [kind for kind, _, _ in first] == ['text', 'name', 'name']:
        return (first[2][1], first[0][1], ''), names, [first[0][2]]
    if rest and [kind for kind, _, _ in rest[0]] == ['text', 'sign', 'text']:
        one, _, many = rest[0]
        return ('', one[1], many[1]), names[1:] + ['n'], [one[2], many[2]]
    # The macro itself.
    return None, [], []


def texts(path, source, tokens, errors):
    """The keys that are marked, and what else looks like a text, both with their place."""
    marked, others, done = [], [], set()
    # What each open bracket belongs to, and whether that is silent or quiet.
    stack = [('', False, False)]
    for i, (kind, value, at) in enumerate(tokens):
        change = depth_of(tokens[i])
        if change < 0:
            stack.pop()
        elif change:
            name = called(tokens, i)
            silent = stack[-1][1] or name in SILENT
            quiet = silent or name in QUIET or stack[-1][2] and value != '{'
            stack.append((name, silent, quiet))
            if name == 't!':
                key, names, found = looked_up(tokens, i)
                done.update(found)
                if key:
                    marked.append((key, place(path, source, at)))
                    wrong = set(names) ^ set(values(key[1] + key[2]))
                    for name in sorted(wrong - {'n'} if key[2] else wrong):
                        errors.append(f'{place(path, source, at)}: {{{name}}} must be both in the '
                                      'text and among its values')
        elif kind == 'text' and at not in done:
            name, _, is_quiet = stack[-1]
            if name in ('n!', 'command::<>') and tokens[i - 1][1] == '(':
                context = tokens[i + 2][1] if tokens[i + 1][1] == 'as' else ''
                marked.append(((context, value, ''), place(path, source, at)))
                errors += [f'{place(path, source, at)}: {{{name}}} needs a name'
                           for name in values(value) if not re.fullmatch(r'\w+', name)]
                continue
            # In a pattern, or compared.
            j = i + 1
            while tokens[j][0] == 'text' or tokens[j][1] in ('|', ')'):
                j += 1
            beside = {tokens[i - 1][1], tokens[i + 1][1]}
            is_used = beside & {'==', '!=', 'extern'} or tokens[j][1] == '=>'
            is_glue = name == 'join' and GLUE.fullmatch(value)
            is_read = re.search('[A-Za-z]{2}', without_names(value)) and not WORD.fullmatch(value)
            if is_glue or is_read and not (is_quiet or is_used):
                others.append((value, place(path, source, at)))
    return marked, others


def letters(text):
    return len(re.findall(r'[^\W\d_]', without_names(text)))


def is_short(text):
    names = values(text)
    has_text = len(names) > 1 and TEXTS & set(names)
    return bool(names) and letters(text) < (LETTERS_BEFORE_TEXT if has_text else LETTERS)


def spoken(text):
    """The sentences that a text from below stands for."""
    done = DONE.match(text)
    if not done:
        return [text]
    return ['{who} ' + text, 'You ' + AFTER_YOU[done[0]] + text[done.end():]]


def read_language(path):
    """The number of forms, and the line of each key."""
    text = path.read_text(encoding='utf8')
    return int(re.search(r'nplurals=\s*(\d+)', text)[1]), read_keys(text)


def read_keys(text):
    keys, fields, line = {}, {}, 1
    for n, row in enumerate([*text.splitlines(), ''], 1):
        found = re.match(r'\s*(msg\S+)?\s*"(.*)"\s*$', row)
        if found:
            field = found[1] or field
            line = line if fields else n
            fields[field] = fields.get(field, '') + plain(found[2])
        elif not row.strip():
            if fields.get('msgid'):
                key = tuple(fields.get(it, '') for it in ('msgctxt', 'msgid', 'msgid_plural'))
                keys[key] = line
            fields = {}
    return keys


def order(key):
    """As the build wants it."""
    return key[1], key[0]


def add(path, forms, keys):
    """Puts entries where they belong. The build then asks for each translation."""
    entries, last = [], ('', '')
    for block in path.read_text(encoding='utf8').rstrip('\n').split('\n\n'):
        # The header stays the first one, and a comment on its own where it is.
        last = next(map(order, read_keys(block)), last)
        entries.append((last, block))
    entries += [(order(key), entry(key, forms)) for key in keys]
    entries.sort(key=lambda it: it[0])
    path.write_text('\n\n'.join(block for _, block in entries) + '\n', encoding='utf8')


def entry(key, forms):
    context, one, many = key
    lines = [f'msgctxt {quoted(context)}'] if context else []
    lines.append(f'msgid {quoted(one)}')
    if many:
        lines.append(f'msgid_plural {quoted(many)}')
    lines += [f'msgstr[{form}] ""' for form in range(forms)] if many else ['msgstr ""']
    return '\n'.join(lines)


def in_words(text):
    """The text of a crate below the window as a key, where each value has a name."""
    count = iter(range(1, 100))
    return re.sub(r'\{(\w*)[^{}]*\}', lambda it: f'{{{it[1] or next(count)}}}', text)


def read_list(path):
    lines = [line.strip() for line in path.read_text(encoding='utf8').splitlines()]
    return [line for line in lines if line and not line.startswith('#')]


def line_for(path, lines):
    """The line with this file, or with a folder around it."""
    path = path.as_posix()
    around = (it for it in lines if it == path or it.endswith('/') and path.startswith(it))
    return next(around, None)


def quoted(text):
    return json.dumps(text, ensure_ascii=False)


def check():
    """The problems, and for each language file its number of forms and the missing keys."""
    errors, marked, below = [], {}, {}
    never, used = read_list(NEVER), set()
    # From below, such as “incomplete”. It can be a name in code, or a value with a context.
    words = set()
    languages = {path: read_language(path) for path in sorted(LANGUAGES.glob('*.po'))}
    # What a text from below is compared with. One that counts often has its “1” in the code.
    known = {path: {without_names(text) for _, one, many in keys
                    for text in (one, one.replace('{n}', '1'), many)}
             for path, (_, keys) in languages.items()}
    errors += [f'{folder} is a new crate. Name it at the top of scripts/check-words.py'
               for folder in sorted(Path('crates').glob('*/src'))
               if folder not in WINDOW + BELOW + WITHOUT]
    for folder in WINDOW + BELOW:
        for path, (source, tokens) in sorted(crate(folder).items()):
            if folder in BELOW:
                words.update(value for kind, value, _ in tokens
                             if kind == 'text' and WORD.fullmatch(value))
            keys, others = texts(path, source, tokens, errors)
            for key, where in keys:
                marked.setdefault(key, where)
            if keys and line_for(path, never):
                errors.append(f'{NEVER}: {path} has marked texts, so name the others one by one')
            for text, where in others:
                exception = line_for(path, never) or f'{path.as_posix()} {quoted(text)}'
                if exception in never:
                    used.add(exception)
                elif folder in WINDOW:
                    errors.append(f'{where}: {quoted(text)} is not marked with t! or n!')
                elif not GLUE.fullmatch(text):
                    for text in spoken(text):
                        below.setdefault(without_names(text), (text, where))
    package = PACKAGE.read_text(encoding='utf8')
    questions = [*QUESTION.finditer(package)]
    marked.update({('', it[1], ''): place(PACKAGE, package, it.start()) for it in questions})
    # Without the word of one system, all texts with this value would be in English there.
    marked.update(dict.fromkeys(COMPUTERS, WORDING))
    if not questions:
        errors.append(f'{PACKAGE} asks for nothing. Check QUESTION in scripts/check-words.py')
    errors += [f'{NEVER}: nothing needs the line {line}' for line in never if line not in used]
    # The window can look up a short text by itself, or in the context of a value.
    found = [text for _, *both in marked for text in both]
    found += [key[1] for _, keys in languages.values() for key in keys if key[0]]
    found = {without_names(text) for text in found}
    wanted = {}
    for text, (written, where) in below.items():
        if is_short(in_words(written)) and text not in found:
            errors.append(f'{where}: {quoted(in_words(written))} is too short for words::say. '
                          'Look it up with t! in the window')
        else:
            wanted[text] = ('', in_words(written), ''), where
    missing = {}
    for path, (forms, keys) in languages.items():
        for key, line in keys.items():
            is_below = {without_names(it) for it in key[1:]} & below.keys()
            # A word from below, or how names stand beside each other, such as {kind} “{name}”.
            is_word = key[0] and (key[1] in words or not letters(key[1]))
            if not (key in marked or is_below or is_word or SYSTEM.fullmatch(key[1])):
                errors.append(f'{path}:{line}: nobody says {quoted(key[1])} any more')
        with_context = {text for context, text, _ in keys if context}
        errors += [f'{path}: {quoted(text)} stands inside of sentences, so its entry needs the '
                   'context of the value, such as "thing", and one with "kind" if a name follows'
                   for text in below if THING.fullmatch(text) and text not in with_context]
        lacking = [(key, where) for key, where in marked.items() if key not in keys]
        lacking += [it for text, it in wanted.items() if text not in known[path]]
        errors += [f'{where}: {path.name} has no {quoted(key[1])}' for key, where in lacking]
        if lacking:
            missing[path] = forms, sorted({key for key, _ in lacking}, key=order)
    return errors, missing


def self_test():
    def put(path, body):
        path = Path(path)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(body, encoding='utf8')
        return path

    def answer():
        errors, missing = check()
        return '\n'.join(errors + [entry(key, forms) for forms, keys in missing.values()
                                   for key in keys])

    here = Path.cwd()
    packer = runpy.run_path(str(Path(__file__).with_name('app-languages.py')))
    with tempfile.TemporaryDirectory() as tmp:
        os.chdir(tmp)
        for folder in WINDOW + BELOW:
            put(folder / 'lib.rs', '')
        kit = Path('crates/ui-kit/src/lib.rs')
        engine = Path('crates/audio-engine/src/lib.rs')
        put(engine, """fn e() {
            ("No device", "1 file is lost", format!("{} files are lost", 2));
            format!("{} loses {n:.1} dB", 3);
            format!("Take {}", 4);
            State("damaged");
            say(concat!("This ", crate::computer!(Title), " plays ", 1, crate::computer!()));
            say(concat!("Not on this ", crate::computer!(), " yet"));
        }""")
        put('crates/app/src/main.rs', """
            mod window;
            #[cfg_attr(target_os = "linux", path = "linux.rs")]
            mod mac;
            #[cfg(test)]
            mod tests;
        """)
        window = put('crates/app/src/window/mod.rs', r"""
            mod part;
            // "One comment" /* /* "Two comments" */ "Still one" */
            #[doc = "For developers"]
            #[cfg(all(test, unix))]
            #[allow(dead_code)]
            pub(crate) fn in_a_test<A, B>() -> [u8; 2] { "In a test" }
            #[cfg(feature = "drive")]
            const DRIVEN: [&str; 2] = ["Driven Moss", "Driven too"];
            #[gpui::test]
            async fn of_gpui() { "Test of GPUI" }
            fn all<'a>() {
                t!("Say \"{name}\"\u{2026} \
                    and more", name);
                t!(r#"A "raw" text"#);
                t!("Open" as button);
                t!(files, "{n} file by {who}" | "{n} files by {who}", who = "me".to_owned());
                t!(files, "One file" | "Many files");
                command::<Undo>("Undo", "cmd-z");
                n!("In {n} s", n = 5);
                n!(concat!("This ", computer!(Title), " only"));
                t!("On this {computer}", computer = computer!());
                t!("Take {n}", n);
                println!("For {} developers", if x { "In There" } else { "And there" });
                if x == "Is Compared" || matches!(x, "Is Matched") {}
                match x { "Is Read" | "Too" => 'a', _ => '"' };
                x.id("Id of a row").when(x, |x| x.child("open-song").child("{who} {n}"));
                (b"For a file", c"For C", br"Raw\", "Moss", "--option", "NAME_OF", "cmd-shift-Z");
                names.join("/");
            }
        """)
        put('crates/app/src/window/part.rs', 'fn p() { t!("In a part"); }')
        put('crates/app/src/mac.rs', 'fn m() { t!("On a Mac"); }')
        put('crates/app/src/linux.rs', 'fn l() { t!("On Linux"); "Not for people"; }')
        put('crates/app/src/tests.rs', 'fn t() { "In all tests" }')
        keys = [('', key, '') for key in (
            'A "raw" text', 'In a part', 'In {n} s', 'No device', 'Not on this {computer} yet',
            'On Linux', 'On a Mac', 'On this {computer}',
            'Say "{name}"\u2026 and more', 'Take {n}', 'This {computer} only', 'To record.', 'Undo',
            '{part} loses {n} dB')]
        keys += [('button', 'Open', ''), ('', '{n} file by {who}', '{n} files by {who}'),
                 ('', 'One file', 'Many files'), ('', '{n} file is lost', '{n} files are lost')]
        keys += COMPUTERS
        language = put(LANGUAGES / 'xx.po', '\n'.join(
            ['msgid ""\nmsgstr ""\n"Plural-Forms: nplurals=2; plural=n > 1;\\n"\n',
             *(entry(key, 2) + '\n' for key in keys)]))
        package = put(PACKAGE, '<key>NSMicrophoneUsageDescription</key><string>To record.</string>'
                               '<key>CFBundleName</key><string>Not for people</string>')
        never = put(NEVER, '# Never\ncrates/app/src/linux.rs "Not for people"\n')
        translated = language.read_text(encoding='utf8')
        clean = answer()
        if clean:
            sys.exit('Invalid self-test fixture: ' + clean)

        no_mark = 'is not marked with t! or n!'
        for path, change, expected in [
            (window, 'fn f() { "Not Marked" }', f'mod.rs:32: "Not Marked" {no_mark}'),
            (kit, 'fn f() { r##"A "#raw"# one"## }', no_mark),
            (window, "x!('\"', \"One b\");", no_mark),
            (window, r'fn f() { "\u{41}b\x63 \"d\"" }', no_mark),
            (window, 'x!("One b" /* " */);', no_mark),
            (window, '/* /* */ */ const A: &str = "One b";', no_mark),
            (window, 'fn f() { x.id(if y { "One b" } else { z }) }', no_mark),
            (window, 'fn f() { x.child(format!("{n} Bars")) }', no_mark),
            (window, 'fn f() { names.join(", ") }', f'", " {no_mark}'),
            (window, 'fn f() { match x { y => "One b" } }', no_mark),
            (window, '#[cfg(not(target_os = "linux"))] const A: &str = "One b";', no_mark),
            (window, '#[cfg(test)] use a::{b, c}; const A: &str = "One b";', no_mark),
            (window, '#[cfg(test)] mod tests { fn f() { "}" } } x!("One b");', no_mark),
            (window, 'fn f() { t!("{n} left") }', '{n} must be both'),
            (window, 'fn f() { t!("Open" as button, n) }', '{n} must be both'),
            (window, 'const A: &str = n!("{} left");', '{} needs a name'),
            (window, 'fn f() { t!("New") }', 'xx.po has no "New"'),
            (window, r't!("A \"b\"\n" as c);', 'msgctxt "c"\nmsgid "A \\"b\\"\\n"\nmsgstr ""'),
            (window, 't!(n, "{n} bar" | "{n} bars");',
             'msgid "{n} bar"\nmsgid_plural "{n} bars"\nmsgstr[0] ""\nmsgstr[1] ""'),
            (window, 'fn f() { n!("{a} is gone" as why, a = b) }',
             'msgctxt "why"\nmsgid "{a} is gone"\nmsgstr ""'),
            (window, 'fn f() { command::<Redo>("Redo", "cmd-Z") }', 'msgid "Redo"'),
            (engine, 'const A: &str = "Too loud";', 'msgid "Too loud"'),
            (engine, 'x!("{} is in {song:?} at {:.1}");', 'msgid "{1} is in {song} at {2}"'),
            (engine, 'x!("Input {}");', '"Input {1}" is too short for words::say'),
            (engine, 'x!("For {who}: {why}");', 'msgid "For {who}: {why}"'),
            (engine, 'x!("has cut {}");', 'msgid "{who} has cut {1}"'),
            (engine, 'x!("uses it in {}");', 'msgid "You use it in {1}"'),
            (engine, 'const A: &str = "the cue point";', 'needs the context of the value'),
            (engine, 'const A: &str = "the project is damaged";', 'has no "the project is damaged"'),
            (language, 'msgid "{kind} “{name}”"\nmsgstr "x"', 'nobody says'),
            (language, 'msgid "Gone"\nmsgstr "x"', f'{language}:78: nobody says "Gone" any more'),
            (language, 'msgctxt "menu"\nmsgid "Undo"\nmsgstr "x"', 'nobody says "Undo"'),
            (language, 'msgid "damaged"\nmsgstr "x"', 'nobody says "damaged"'),
            (package, '<key>NSCameraUsageDescription</key><string>To see.</string>',
             f'{package}:2: xx.po has no "To see."'),
            (never, 'crates/app/src/mac.rs', 'nothing needs the line crates/app/src/mac.rs'),
            (never, 'crates/app/src/mac.rs "Gone"', 'nothing needs the line'),
            (never, 'crates/app/src/window/part.rs', 'part.rs has marked texts'),
            # These are right.
            (window, '#[cfg(test)] mod tests { fn f() { "}" } }', None),
            (window, '#[cfg(test)] const A: &str = b! { 1 }.of("In a test");', None),
            (window, 'fn f() { n!("Open") }', 'xx.po has no "Open"'),
            (language, 'msgctxt "why"\nmsgid "damaged"\nmsgstr "x"', None),
            (language, 'msgctxt "thing"\nmsgid "{kind} “{name}”"\nmsgstr "x"', None),
            (language, 'msgid "No space (os error {n})"\nmsgstr "x"', None),
            (engine, 'text.replacen("Undo It", "Undo Part of It", 1);', None),
            (engine, '#[cfg(test)] mod tests { fn f() { "In a test" } }', None),
        ]:
            before = path.read_text(encoding='utf8')
            path.write_text(f'{before}\n{change}\n', encoding='utf8')
            found = answer()
            if expected not in found if expected else found:
                sys.exit(f'Self-test: {change!r} in {path} gives {found!r}, not {expected!r}')
            path.write_text(before, encoding='utf8')

        for key in COMPUTERS:
            put(language, translated.replace(entry(key, 2) + '\n', ''))
            if f'xx.po has no "{key[1]}"' not in answer():
                sys.exit(f'Self-test: nobody misses the word “{key[1]}” for this computer')
        put(language, translated)

        looper = put('crates/looper/src/lib.rs', '')
        if f'{looper.parent} is a new crate' not in answer():
            sys.exit('Self-test: a new crate is not seen')
        shutil.rmtree(looper.parents[1])

        part = Path('crates/app/src/window/part.rs')
        before = part.read_text(encoding='utf8')
        put(part, 'fn p() { t!("In a part"); t!("A new one" as menu); t!(n, "{n} bar" | "{n} bars"); }')
        for path, (forms, keys) in check()[1].items():
            add(path, forms, keys)
        keys = [*read_language(language)[1]]
        if answer() or keys != sorted(keys, key=order) or len(keys) != 23:
            sys.exit(f'Self-test: --add leaves {keys} and {answer()!r}')
        put(part, before)
        put(language, translated)

        # Programs for translators wrap long texts. What packs the app has to read them, too.
        put(language, 'msgid ""\nmsgstr ""\n\nmsgid ""\n"To "\n"record."\nmsgstr ""\n"Zum "\n"Aufnehmen."\n')
        found = packer['translations'](language)
        if found.get('To record.') != 'Zum Aufnehmen.':
            sys.exit(f'Self-test: scripts/app-languages.py reads {found} from a wrapped text')
        put(language, translated)

        put(package, '')
        if 'asks for nothing' not in answer() or 'nobody says "To record."' not in answer():
            sys.exit('Self-test: the questions of macOS can be lost')
        os.chdir(here)
    print('Self-test of the texts passed')


if __name__ == '__main__':
    if sys.argv[1:] == ['--self-test']:
        self_test()
    else:
        os.chdir(Path(__file__).resolve().parents[1])
        problems, missing = check()
        if sys.argv[1:] == ['--add']:
            for path, (forms, keys) in missing.items():
                add(path, forms, keys)
                print(f'Translate the {len(keys)} new entries in {path}')
            problems, missing = check()
        for problem in problems:
            print(problem)
        if missing:
            print('With --add, this script puts the missing entries into the language files.')
        sys.exit(int(bool(problems)))
