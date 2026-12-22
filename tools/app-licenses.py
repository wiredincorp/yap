"""Rewrites the app's part of THIRD-PARTY-NOTICES.md and LICENSES/app-crates.txt.

Lists every crate linked into yap.exe by license, and gathers the license texts
the crates ship with, each text once. Run from anywhere: python tools/app-licenses.py
"""
import collections
import json
import pathlib
import re
import subprocess

ROOT = pathlib.Path(__file__).resolve().parent.parent
TARGET = 'x86_64-pc-windows-msvc'


def cargo(*arguments):
    return subprocess.run(['cargo', *arguments], cwd=ROOT, check=True, capture_output=True, encoding='utf8').stdout


tree = cargo('tree', '-p', 'yap-gpui', '-e', 'normal', '--target', TARGET, '--prefix', 'none', '--format', '{p}')
linked = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
packages = [
    p for p in json.loads(cargo('metadata', '--format-version', '1', '--filter-platform', TARGET))['packages']
    if (p['name'], 'v' + p['version']) in linked and p['source']
]
packages.sort(key=lambda p: (p['name'], p['version']))

by_license = collections.defaultdict(list)
texts = collections.defaultdict(list)
bare = []
for p in packages:
    terms = ' OR '.join(sorted(re.split(r' OR |/', p['license']))) if ' AND ' not in p['license'] else p['license']
    by_license[terms].append(p['name'])
    folder = pathlib.Path(p['manifest_path']).parent
    files = sorted(f for f in folder.iterdir() if f.is_file() and re.match(r'(?i)(licen[cs]e|copying|notice|unlicense|copyright)', f.name))
    if not files:
        bare.append(p)
    for file in files:
        text = file.read_text(encoding='utf8', errors='replace').replace('\r\n', '\n').strip()
        texts[text].append(f"{p['name']} {p['version']}")

out = ['License texts of the crates linked into yap.exe.', 'Written by tools/app-licenses.py.', '']
if bare:
    out += ['These crates ship no license file. Their stated license and authors:', '']
    out += [f"  {p['name']} {p['version']}: {p['license']}; {', '.join(p['authors']) or p['repository'] or 'no author given'}" for p in bare]
    out.append('')
for text, crates in sorted(texts.items(), key=lambda item: item[1]):
    out += ['=' * 78, ', '.join(dict.fromkeys(crates)), '=' * 78, '', text, '']
(ROOT / 'LICENSES/app-crates.txt').write_text('\n'.join(out), encoding='utf8', newline='\n')

table = ['| Crates | License |', '|---|---|']
table += [f"| {', '.join(dict.fromkeys(names))} | {terms} |" for terms, names in sorted(by_license.items(), key=lambda item: -len(item[1]))]
notices = ROOT / 'THIRD-PARTY-NOTICES.md'
start, end = '<!-- app crates -->\n', '<!-- /app crates -->\n'
head, rest = notices.read_text(encoding='utf8').split(start)
notices.write_text(head + start + '\n'.join(table) + '\n' + end + rest.split(end)[1], encoding='utf8', newline='\n')
print(len(packages), 'crates,', len(texts), 'texts,', len(bare), 'without a file')
