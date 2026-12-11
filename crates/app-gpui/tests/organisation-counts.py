"""Read-only inspection of phase-owned synthetic organisation records."""
import json, os, pathlib, sqlite3, sys
profile = pathlib.Path(sys.argv[1]).resolve(strict=True)
root = pathlib.Path(os.environ['SILLON_NATIVE_ROOT'], 'p11.5e', 'profiles').resolve(strict=True)
assert profile != root and profile.is_relative_to(root)
with sqlite3.connect((profile/'data/history.db').as_uri()+'?mode=ro', uri=True) as db:
    db.row_factory = sqlite3.Row
    result = {name: [dict(row) for row in db.execute(sql)] for name, sql in {
        'folders': 'SELECT id,name,pinned,position FROM playlist_folders ORDER BY position,id',
        'members': 'SELECT playlist_id,folder_id,title FROM playlist_folder_items ORDER BY playlist_id',
        'tags': 'SELECT playlist_id,tag_key FROM playlist_tags ORDER BY playlist_id,tag_key',
        'filters': 'SELECT id,name FROM playlist_saved_filters ORDER BY id',
    }.items()}
print(json.dumps(result))
