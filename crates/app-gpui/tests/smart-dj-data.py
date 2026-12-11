"""Read only synthetic Smart/DJ persistence; never emit keys, prompts or account IDs."""
import json
import os
import pathlib
import sqlite3
import sys
import tomllib

profile = pathlib.Path(sys.argv[1]).resolve()
root = pathlib.Path(os.environ['SILLON_NATIVE_ROOT'], 'p11.5e', 'profiles').resolve()
assert profile != root and profile.is_relative_to(root)
config = tomllib.loads((profile / 'config/config.toml').read_text(encoding='utf-8-sig'))
assert 0 <= config['volume'] <= 5
with sqlite3.connect((profile / 'data/history.db').as_uri()+'?mode=ro', uri=True) as db:
    definitions = [dict(name=name, rules=json.loads(rules)) for name, rules in db.execute('SELECT name,rules_json FROM smart_playlists ORDER BY name')]
queue = None
if (profile / 'data/ytm.db').exists():
    with sqlite3.connect((profile / 'data/ytm.db').as_uri()+'?mode=ro', uri=True) as db:
        row = db.execute('SELECT snapshot FROM queue_state WHERE id=1').fetchone()
        if row:
            raw = json.loads(row[0])
            queue = dict(current=raw['current'], items=[dict(entry=x['entry'], dj=x.get('dj', False), title=x['track']['title']) for x in raw['items']])
print(json.dumps(dict(definitions=definitions, queue=queue)))
