"""Read-only synthetic history verification; emits counts only."""
import json, os, pathlib, sqlite3, sys
profile=pathlib.Path(sys.argv[1]).resolve(strict=True)
root=pathlib.Path(os.environ['SILLON_NATIVE_ROOT'], 'p11.5e', 'profiles').resolve(strict=True)
assert profile != root and profile.is_relative_to(root)
with sqlite3.connect((profile/'data/history.db').as_uri()+'?mode=ro',uri=True) as db:
    result=dict(plays=db.execute('SELECT COUNT(*) FROM plays').fetchone()[0],snapshots=db.execute("SELECT COUNT(*) FROM playlist_snapshots WHERE state='ready'").fetchone()[0])
    result['seeded_snapshots']=db.execute("SELECT COUNT(*) FROM playlist_snapshots WHERE state='ready' AND id IN (1,2)").fetchone()[0]
print(json.dumps(result))
