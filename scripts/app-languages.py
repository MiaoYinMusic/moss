#!/usr/bin/env python3
"""Tell macOS which languages Moss.app speaks, and what it asks for in each of them.

    scripts/app-languages.py target/Moss.app

System Settings offers these languages for Moss, and the dialogs of macOS inside of Moss follow.
The questions, such as for the microphone, stand in English in scripts/bundle.sh. Their
translations come from the language files, where scripts/check-words.py looks for them.
"""
import json
import plistlib
import re
import sys
from pathlib import Path

LANGUAGES = Path(__file__).resolve().parents[1] / 'crates/ui-kit/languages'
# There is no file for them, but Moss starts in the same language there. See X-System in the file.
ALSO = {'zh-Hans': ['zh-Hant']}


def translations(path):
    """Of the entries without a context. Programs for translators wrap long texts."""
    text = path.read_text(encoding='utf8').replace('"\n"', '')
    pairs = re.findall(r'\n\n(?:#.*\n)*msgid (".*")\nmsgstr (".*")(?=\n)', text)
    return {json.loads(english): json.loads(translated) for english, translated in pairs}


def main(app):
    contents = Path(app) / 'Contents'
    info = plistlib.loads((contents / 'Info.plist').read_bytes())
    questions = {key: text for key, text in info.items() if key.endswith('UsageDescription')}
    if not questions:
        sys.exit(f'{app} asks for nothing. Check how scripts/app-languages.py finds the questions.')
    spoken = {info['CFBundleDevelopmentRegion']: questions}
    for path in sorted(LANGUAGES.glob('*.po')):
        known = translations(path)
        for text in questions.values():
            if not known.get(text):
                sys.exit(f'{path} has no {text!r}')
        translated = {key: known[text] for key, text in questions.items()}
        spoken.update(dict.fromkeys([path.stem, *ALSO.get(path.stem, [])], translated))
    for code, strings in spoken.items():
        folder = contents / 'Resources' / f'{code}.lproj'
        folder.mkdir()
        (folder / 'InfoPlist.strings').write_bytes(plistlib.dumps(strings))


if __name__ == '__main__':
    main(*sys.argv[1:])
