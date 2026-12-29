#!/usr/bin/env python3
"""Check translated Markdown, local links and references shared with Moss."""
import html
import os
import re
import sys
import tempfile
import unicodedata
from pathlib import Path
from urllib.parse import unquote, urlsplit

LINK = re.compile(r'\[([^\]]*)\]\((<[^>]+>|(?:[^()\s]|\([^()]*\))+)(?:\s+"[^"]*")?\)')
HTML = re.compile(r'(?:href|src)=["\']([^"\']+)["\']')
# The rules for agents. They are read at the start of every session, so there is only one edition.
ONLY_ENGLISH = Path('AGENTS.md')
HAN = re.compile(r'[\u3400-\u9fff\uf900-\ufaff\U00020000-\U000323af]')


def slug(title):
    title = re.sub(r'(?<!\w)_{1,2}([^_]+)_{1,2}(?!\w)', r'\1', title)
    title = html.unescape(LINK.sub(r'\1', title)).strip().lower()
    title = re.sub(r'<[^>]+>|\*|\s+#+$', '', title)
    return ''.join('-' if c == ' ' else c for c in title
                   if c in ' -_' or unicodedata.category(c)[0] in 'LMN')


def language(path):
    parts = path.parts
    if parts[:2] in [('docs', 'en'), ('docs', 'zh')]:
        return parts[1]
    if path.name == 'README.zh-CN.md':
        return 'zh'
    if path.parent == Path('docs') or path.name == 'THIRD_PARTY_NOTICES.md':
        return None
    return 'en'


def inspect(path, errors):
    levels, blocks, tables, links = [], [], [], []
    items = images = 0
    anchors = set()
    fence = ''
    previous = ''
    table = False
    lang = language(path)
    bold = None
    for n, line in enumerate(path.read_text(errors='replace').splitlines() + [''], 1):
        where = f'{path}:{n}'
        if '\ufffd' in line:
            errors.append(f'{where}: broken character')
        line = line.strip()
        if fence:
            if lang == 'en' and HAN.search(line):
                errors.append(f'{where}: Chinese in English text')
            if not line.strip(fence[0]) and len(line) >= len(fence):
                fence = ''
                previous = line
            continue
        start = re.match(r'(`{3,}|~{3,})\s*(\S*)', line)
        boundary = start or re.match(r'#{1,6}\s', line)
        if previous and boundary:
            kind = 'code block' if start else 'heading'
            errors.append(f'{where}: missing blank line before {kind}')
        if bold and (not line or boundary or re.match(r'(?:[-*+]|\d+[.)])\s|\|', line)):
            errors.append(f'{bold}: odd number of ** in paragraph')
            bold = None
        if start:
            previous = ''
            table = False
            fence = start[1]
            blocks.append(start[2])
            continue
        heading = re.match(r'^(#{1,6})\s+(.*)', line)
        tag = re.match(r'<h([1-6])\b[^>]*>(.*?)</h\1>', line, re.I)
        if tag:
            heading = ('', '#' * int(tag[1]), tag[2])
        if heading:
            levels.append(len(heading[1]))
            base = anchor = slug(heading[2])
            i = 0
            while anchor in anchors:
                i += 1
                anchor = f'{base}-{i}'
            anchors.add(anchor)
        line = re.sub(r'(`+).*?\1', 'CODE', line)
        if re.sub(r'\\\*', '', line).count('**') % 2:
            bold = None if bold else where
        if '|' in previous and '|' in line and re.fullmatch(r'[|: -]+', line) and '-' in line:
            tables.append(2)
            table = True
        elif table and '|' in line:
            tables[-1] += 1
        else:
            table = False
        previous = line
        items += bool(re.match(r'(?:[-*+]|\d+[.)])\s', line))
        images += len(re.findall(r'!\[|<img\b', line))
        switch = bool(re.fullmatch(r'\[(?:简体中文|中文|English)\]\([^)]+\)|<a href="[^"]+">(?:简体中文|中文|English)</a>', line))
        if lang == 'en' and not switch and HAN.search(line):
            errors.append(f'{where}: Chinese in English text')
        urls = [m[2].strip('<>') for m in LINK.finditer(line)] + HTML.findall(line)
        ref = re.match(r'^\[[^]]+\]:\s+(\S+)', line)
        if ref:
            urls.append(ref[1].strip('<>'))
        for url in urls:
            u = urlsplit(url)
            if u.scheme or u.netloc:
                continue
            dest = Path(os.path.normpath(path.parent / unquote(u.path))) if u.path else path
            document = dest.suffix == '.md' or dest.parts[:2] in [('docs', 'en'), ('docs', 'zh')]
            foreign = language(dest) not in (None, lang) and dest != ONLY_ENGLISH
            if document and lang and foreign and not switch:
                errors.append(f'{where}: wrong language {dest}')
            links.append((where, dest, unquote(u.fragment)))
    if fence:
        errors.append(f'{path}: unclosed code block')
    return dict(headings=levels, blocks=blocks, tables=tables, items=items, images=images), anchors, links


def check():
    errors, shapes, anchors, links = [], {}, {}, []
    for root, dirs, files in os.walk('.'):
        dirs[:] = sorted(set(dirs) - {'.git', 'target', 'vendor', 'node_modules', '__pycache__'})
        for name in sorted(files):
            path = Path(root) / name
            if path.suffix == '.md' and name != 'THIRD_PARTY_NOTICES.md':
                shapes[path], anchors[path], found = inspect(path, errors)
                links.extend(found)
            elif path.suffix in ('.rs', '.toml', '.sh', '.py', '.txt', '.cpp', '.h', '.c', '.m', '.mm'):
                for n, line in enumerate(path.read_text().splitlines(), 1):
                    for doc in re.findall(r'\bdocs/[\w./-]+\.md\b', line):
                        if not Path(doc).is_file():
                            errors.append(f'{path}:{n}: missing {doc}')
    for where, dest, anchor in links:
        if not dest.exists():
            errors.append(f'{where}: missing {dest}')
        elif anchor and anchor not in anchors.get(dest / 'README.md' if dest.is_dir() else dest, set()):
            errors.append(f'{where}: missing {dest}#{anchor}')

    en, zh = Path('docs/en'), Path('docs/zh')
    names = {p.relative_to(d) for d in (en, zh) for p in d.rglob('*') if p.is_file()}
    names |= {Path('agents/action-list.md'), Path('development/ui-tests.md')}
    pairs = [(en / name, zh / name) for name in sorted(names)]
    crates = Path('crates')
    for d in [Path('.'), crates, *sorted(crates.glob('*'))]:
        if d.is_dir():
            pairs.append((d / 'README.md', d / 'README.zh-CN.md'))
    for a, b in pairs:
        for p in (a, b):
            if not p.is_file():
                errors.append(f'{p}: missing translation')
        if a in shapes and b in shapes:
            for key in shapes[a]:
                if shapes[a][key] != shapes[b][key]:
                    errors.append(f'{a} and {b}: different {key}')

    src = crates / 'actions/src'
    actions = set()
    # all() also registers the file and measurement jobs.
    registry = (src / 'actions/mod.rs').read_text()
    for group in re.findall(r'([a-z_]+)::ACTIONS', registry):
        p = src / ('jobs/mod.rs' if group == 'jobs' else f'actions/{group}.rs')
        source = re.sub(r'^\s*//.*', '', p.read_text(), flags=re.M)
        actions.update(re.findall(r'\baction::<\w+>\(\s*"([a-z_0-9]+)"', source))
    for d in (en, zh):
        p = d / 'agents/action-list.md'
        if p.is_file():
            listed = re.findall(r'`([^`\n]+)`', p.read_text(errors='replace'))
            for name in sorted(actions ^ set(listed)):
                errors.append(f'{p}: {"missing" if name in actions else "unknown"} action {name}')
            for name in sorted(set(listed)):
                if listed.count(name) > 1:
                    errors.append(f'{p}: duplicate action {name}')

    stories = [p for p in sorted(Path('scripts/ui-tests').glob('[!.]*')) if p.suffix in ('.py', '.txt')]
    for d in (en, zh):
        p = d / 'development/ui-tests.md'
        if p.is_file():
            rows = {row[1]: n for n, line in enumerate(p.read_text(errors='replace').splitlines(), 1)
                    if (row := re.match(r'\|\s*`([^`]+)`\s*\|', line))}
            for story in stories:
                if story.stem not in rows:
                    errors.append(f'{p}:{max(rows.values(), default=1)}: no row for {story}')
    return errors


def self_test():
    def put(name, body=''):
        p = Path(name)
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(body)
        return p

    here = Path.cwd()
    with tempfile.TemporaryDirectory() as tmp:
        os.chdir(tmp)
        for d in (Path('.'), Path('crates'), Path('crates/actions')):
            put(d / 'README.md')
            put(d / 'README.zh-CN.md')
        put('crates/actions/src/jobs/mod.rs', 'action::<Job>("export",')
        put('crates/actions/src/actions/mod.rs', 'edit::ACTIONS, crate::jobs::ACTIONS')
        code = put('crates/actions/src/actions/edit.rs', 'action::<Edit>("edit",')
        for lang in ('zh', 'en'):
            put(f'docs/{lang}/agents/action-list.md', '`edit` `export`')
            put(f'docs/{lang}/development/ui-tests.md', '| Story |\n| --- |\n| `mix` |')
        for name in ('mix.py', 'run.sh'):
            put(f'scripts/ui-tests/{name}')
        zh = Path('docs/zh')
        en = Path('docs/en')
        put(zh / 'a.md', '# 歌！\n\n# 歌！\n[歌](#歌-1) [规则](../../AGENTS.md#rules)')
        rules = put('AGENTS.md', '# Rules')
        page = put(en / 'a.md', '# Song!\n\n# Song!\n[s](#song-1) `歌`\n[中文](../zh/a.md)')
        for d in (zh, en):
            put(d / 'b.md', '~~~rust\n**\n~~~\n\n**one\ntwo** `**`\n\n| Name |\n| --- |\n| one |')
        clean = check()
        if clean:
            sys.exit('Invalid self-test fixture: ' + clean[0])
        for path, change, expected in [
            (page, None, 'missing translation'), (Path('crates/README.md'), None, 'missing translation'),
            (page, '## Song', 'before heading'), (page, '~~~\n~~~', 'before code block'),
            (page, '**one\n\ntwo**', 'odd number'), (page, '**end', 'odd number'),
            (page, '## Song', 'headings'), (page, '```rust\n```', 'blocks'),
            (en / 'b.md', '| two |', 'tables'),
            (page, '| a |\n|---|', 'tables'), (page, '- item', 'items'),
            (page, '![image](a.md)', 'images'), (page, '[bad](bad.md)', 'missing docs'),
            (page, '[bad](#song-2)', '#song-2'), (page, '[bad](../zh/a.md)', 'wrong language'),
            (zh / 'a.md', '[坏](#歌-2)', '#歌-2'),
            (rules, '[bad](bad.md)', 'missing bad.md'), (rules, '[bad](README.zh-CN.md)', 'wrong language'),
            (page, 'cut\ufffd', 'a.md:6: broken character'), (page, 'cut\udce6', 'a.md:6: broken character'),
            (page, '歌', 'Chinese'), (code, 'action::<Add>("new",', 'missing action'),
            (en / 'agents/action-list.md', '`other`', 'unknown action'),
            (zh / 'agents/action-list.md', '`edit`', 'duplicate action'),
            (code, '// docs/' + 'missing.md', 'missing docs'),
        ]:
            old = path.read_text()
            if change is None:
                path.unlink()
            else:
                # The second broken character above is a single byte that is no UTF-8.
                path.write_text(old + '\n' + change, errors='surrogateescape')
            if not any(expected in e for e in check()):
                sys.exit(f'Self-test missed {expected} in {path}')
            path.write_text(old)
        for story in ('new.py', 'new.txt'):
            path = put(f'scripts/ui-tests/{story}')
            for d in (en, zh):
                guide = d / 'development/ui-tests.md'
                if f'{guide}:3: no row for {path}' not in check():
                    sys.exit(f'Self-test missed {path} in {guide}')
            path.unlink()
        os.chdir(here)
    print('Documentation self-test passed')


if __name__ == '__main__':
    if sys.argv[1:] == ['--self-test']:
        self_test()
    else:
        os.chdir(Path(__file__).resolve().parents[1])
        problems = check()
        for problem in problems:
            print(problem)
        sys.exit(int(bool(problems)))
