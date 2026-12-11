"""Read only the synthetic P11.5e smart definitions, with their stored rules text verbatim."""
import json
import os
import pathlib
import sqlite3
import sys
import tomllib

profile = pathlib.Path(sys.argv[1]).resolve()
roots = [pathlib.Path(os.environ['SILLON_NATIVE_ROOT'], phase, 'profiles').resolve() for phase in ('p11.5e', 'p11.5g')]
assert any(profile != root and profile.is_relative_to(root) for root in roots)
config = tomllib.loads((profile / 'config/config.toml').read_text(encoding='utf-8-sig'))
assert 0 <= config['volume'] <= 5
with sqlite3.connect((profile / 'data/history.db').as_uri() + '?mode=ro', uri=True) as db:
    rows = db.execute('SELECT id,name,rules_json FROM smart_playlists ORDER BY name').fetchall()
print(json.dumps({name: dict(id=key, raw=raw, rules=json.loads(raw)) for key, name, raw in rows}))
