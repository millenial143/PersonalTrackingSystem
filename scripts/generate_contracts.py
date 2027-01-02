#!/usr/bin/env python3
"""Generate TypeScript from checked-in schemars schemas; no manually copied DTOs.
Run cargo run -p pts-domain --example generate from apps/desktop first. --check detects drift.
"""
import argparse
import json
from pathlib import Path
root = Path(__file__).resolve().parent.parent
schemas = {p.stem: json.loads(p.read_text()) for p in sorted((root / 'schemas').glob('*.json'))}
def ts(s):
    if s is True: return 'unknown'
    if s is False: return 'never'
    if '$ref' in s: return s['$ref'].split('/')[-1]
    if 'const' in s: return json.dumps(s['const'], ensure_ascii=False)
    if 'enum' in s: return ' | '.join(json.dumps(v, ensure_ascii=False) for v in s['enum'])
    for key in ('anyOf', 'oneOf'):
        if key in s: return ' | '.join('(' + ts(x) + ')' for x in s[key])
    if 'allOf' in s: return ' & '.join('(' + ts(x) + ')' for x in s['allOf'])
    kind = s.get('type')
    if isinstance(kind, list): return ' | '.join(ts(dict(s, type=k)) for k in kind)
    if kind == 'null': return 'null'
    if kind == 'string': return 'string'
    if kind in ('integer', 'number'): return 'number'
    if kind == 'boolean': return 'boolean'
    if kind == 'array': return '(' + ts(s.get('items', {})) + ')[]'
    if kind == 'object' or 'properties' in s:
        props = s.get('properties', {})
        required = s.get('required', [])
        lines = [json.dumps(k) + ('' if k in required else '?') + ': ' + ts(v) + ';' for k,v in props.items()]
        extra = s.get('additionalProperties', True)
        if extra is not False: lines.append('[key: string]: ' + ts(extra) + ';')
        return '{ ' + ' '.join(lines) + ' }'
    return 'unknown'
all_types = {}
for name,schema in schemas.items():
    for subname,definition in schema.get('$defs', {}).items():
        value = ts(definition)
        if subname in all_types and all_types[subname] != value: raise RuntimeError('Conflicting schema ' + subname)
        all_types[subname] = value
    all_types[name] = ts(schema)
text = '// Generated from Rust schemars JSON schemas. Do not edit.\n' + '\n'.join('export type ' + name + ' = ' + value + ';' for name,value in sorted(all_types.items())) + '\nexport type ProjectsListResult = ProjectsList;\nexport type TasksListResult = TasksList;\n'
p = root / 'apps/desktop/src/contracts.ts'
args = argparse.ArgumentParser(); args.add_argument('--check', action='store_true'); check = args.parse_args().check
if check:
    if not p.exists() or p.read_text() != text: raise SystemExit('Generated contracts are stale')
else:
    p.parent.mkdir(parents=True, exist_ok=True); p.write_text(text)
