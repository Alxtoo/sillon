"""Offline queue seed/check; only the P11.4c synthetic root is accepted."""
import json
import os
import pathlib
import sqlite3
import sys
import tomllib

mode, arg = sys.argv[1:]
profile = pathlib.Path(arg).resolve()
root = pathlib.Path(os.environ['SILLON_NATIVE_ROOT'], 'p11.5e', 'profiles').resolve()
assert profile.is_relative_to(root) and profile != root
settings = tomllib.loads((profile / "config/config.toml").read_text(encoding="utf-8-sig"))
assert 0 <= settings["volume"] <= 5
path = profile / "data/ytm.db"
if mode == "seed":
    assert not path.exists()
    def item(entry, n):
        return dict(entry=entry, suggested=entry == 50, dj=False, track=dict(
            video_id=f"p11{n:08d}", title=f"Fixture track {n}",
            artists=[dict(name="Synthetic silence", id=None)],
            album=dict(name="Fixture album", id="fixture-album"), duration_s=60,
            thumbnail="https://i.ytimg.com/vi/p112fixture/default.jpg"))
    snapshot = dict(version=1, items=[item(10,0),item(20,1),item(30,1),item(40,2),item(50,3)],
                    current=0, repeat="off", unshuffled=None, next_entry=51, position_s=12.0)
    with sqlite3.connect(path) as db:
        db.execute("CREATE TABLE queue_state (id INTEGER PRIMARY KEY CHECK (id = 1), snapshot TEXT NOT NULL, saved_at INTEGER NOT NULL)")
        db.execute("PRAGMA user_version = 1")
        db.execute("INSERT INTO queue_state VALUES (1, ?, 1)", (json.dumps(snapshot),))
else:
    assert mode in ("verify", "verify-restored")
    with sqlite3.connect(path.as_uri()+"?mode=ro", uri=True) as db:
        snapshot = json.loads(db.execute("SELECT snapshot FROM queue_state WHERE id=1").fetchone()[0])
    expected = [10,20,50] if mode == "verify-restored" else [10,30,20,50]
    assert [i["entry"] for i in snapshot["items"]] == expected, snapshot
    assert snapshot["current"] == 0 and snapshot["repeat"] == "one"
    assert snapshot["unshuffled"] is None
    assert 11 <= snapshot["position_s"] <= 13, snapshot["position_s"]
    (profile / ("queue-restored-identity.json" if mode == "verify-restored" else "queue-persisted.json")).write_text(json.dumps(snapshot, indent=2), encoding="utf-8")
print(mode + " passed")
