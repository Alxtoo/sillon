"""P11.7a cross-build round trip on synthetic profiles (Python 3.11+, run with -I).

Each direction seeds a fresh `AppPaths::under` root with one build's `fallback_roundtrip`
example, lets the other build read and rewrite every format, lets the seeding build rewrite
it again, and diffs a canonical dump after every step:

    py -I tools/fallback-roundtrip.py --candidate <exe> --fallback <exe> --out <empty dir>

`dump` combines the harness's own dump (config, decrypted sessions, queue) with every row of
every table in ytm.db and history.db, read here independently of either build, and the SHA-256
of every file under config/extensions and config/extensions-data. Nothing runs an extension
here, so any change in either tree is a loss. A negative control then edits an extension
script and deletes a data sentinel on a copy, and fails the run if the diff misses either.
"""
import argparse, hashlib, json, shutil, sqlite3, subprocess, sys
from pathlib import Path


def run(exe, command, root):
    result = subprocess.run([str(exe), command, str(root)], capture_output=True, text=True)
    if result.returncode != 0:
        raise SystemExit(f"{exe} {command} failed ({result.returncode}):\n{result.stderr}")
    return result.stdout


def database(path):
    if not path.exists():
        return None
    conn = sqlite3.connect(f"file:{path.as_posix()}?mode=ro", uri=True)
    try:
        out = {"user_version": conn.execute("PRAGMA user_version").fetchone()[0], "schema": [], "rows": {}}
        objects = conn.execute(
            "SELECT type, name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name"
        ).fetchall()
        for kind, name, sql in objects:
            out["schema"].append([kind, name, sql])
            if kind == "table":
                rows = conn.execute(f'SELECT * FROM "{name}"').fetchall()
                out["rows"][name] = sorted(
                    [[v.hex() if isinstance(v, bytes) else v for v in row] for row in rows], key=repr
                )
        return out
    finally:
        conn.close()


def dump(exe, root):
    data = json.loads(run(exe, "dump", root))
    data["ytm.db"] = database(root / "data" / "ytm.db")
    data["history.db"] = database(root / "data" / "history.db")
    data["extension_files"] = {
        str(p.relative_to(root)).replace("\\", "/"): hashlib.sha256(p.read_bytes()).hexdigest()
        for tree in ("extensions", "extensions-data")
        for p in sorted((root / "config" / tree).rglob("*"))
        if p.is_file()
    }
    return data


# Per-extension runtime data lives beside the extensions folder (crates/extensions/src/lib.rs).
SENTINEL = Path("config") / "extensions-data" / "p117-fixture" / "p117-sentinel.txt"
SCRIPT = Path("config") / "extensions" / "p117-fixture" / "main.mjs"


def negative_control(seeder, root, base, copy):
    """The diff must report an in-place script edit and a deleted data file."""
    shutil.copytree(root, copy)
    (copy / SCRIPT).write_bytes((copy / SCRIPT).read_bytes() + b"\n// changed\n")
    (copy / SENTINEL).unlink()
    found = diff(base, dump(seeder, copy))
    want = [str(SCRIPT).replace("\\", "/"), str(SENTINEL).replace("\\", "/")]
    return all(any(w in d for d in found) for w in want)


def diff(a, b, path=""):
    if type(a) is not type(b):
        return [f"{path}: {a!r} -> {b!r}"]
    if isinstance(a, dict):
        out = []
        for k in sorted(set(a) | set(b)):
            if k not in b:
                out.append(f"{path}/{k}: dropped")
            elif k not in a:
                out.append(f"{path}/{k}: added")
            else:
                out += diff(a[k], b[k], f"{path}/{k}")
        return out
    if "/rows/" in path and isinstance(a, list):
        before, after = {repr(r) for r in a}, {repr(r) for r in b}
        gone, new = sorted(before - after), sorted(after - before)
        return [f"{path}: -{len(gone)} +{len(new)} rows; e.g. -{gone[:2]} +{new[:2]}"] if gone or new else []
    if isinstance(a, list) and len(a) == len(b):
        return [d for i, (x, y) in enumerate(zip(a, b)) for d in diff(x, y, f"{path}[{i}]")]
    return [] if a == b else [f"{path}: {a!r} -> {b!r}"]


def schema_lines(path):
    conn = sqlite3.connect(f"file:{path.as_posix()}?mode=ro", uri=True)
    try:
        lines = [f"user_version {conn.execute('PRAGMA user_version').fetchone()[0]}"]
        for kind, name, sql in conn.execute(
            "SELECT type, name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name"
        ):
            lines.append(f"{kind} {name} {sql or ''}")
        return lines
    finally:
        conn.close()


def fixtures(root, out):
    """In-tree test fixtures, exactly as the seeding build wrote them."""
    out.mkdir()
    data = root / "data"
    lines = ["[ytm.db]", *schema_lines(data / "ytm.db"), "[history.db]", *schema_lines(data / "history.db")]
    (out / "fallback-f7e0f81-schema.txt").write_text("\n".join(lines) + "\n", newline="\n")
    (out / "config.toml").write_bytes((root / "config" / "config.toml").read_bytes())
    conn = sqlite3.connect(f"file:{(data / 'ytm.db').as_posix()}?mode=ro", uri=True)
    (out / "queue.json").write_text(conn.execute("SELECT snapshot FROM queue_state").fetchone()[0], newline="\n")
    conn.close()
    conn = sqlite3.connect(f"file:{(data / 'history.db').as_posix()}?mode=ro", uri=True)
    for name, rules in conn.execute("SELECT name, rules_json FROM smart_playlists"):
        kind = "nested" if name.startswith("Nested") else "flat"
        (out / f"smart-{kind}.json").write_text(rules + "\n", newline="\n")
    conn.close()


def direction(name, seeder, other, out, fixture_dir=None):
    root = out / name
    run(seeder, "seed", root)
    if fixture_dir:
        fixtures(root, fixture_dir)
    (root / SENTINEL).parent.mkdir(parents=True, exist_ok=True)
    (root / SENTINEL).write_text("P11.7a extension data sentinel\n")
    if not (root / SCRIPT).is_file():
        raise SystemExit(f"seed did not write {SCRIPT}")
    steps = [("seeded", dump(seeder, root))]
    run(other, "rewrite", root)
    steps.append(("other rewrote", dump(seeder, root)))
    run(seeder, "rewrite", root)
    steps.append(("seeder rewrote", dump(seeder, root)))
    # The other build must also read the result back exactly as the seeder does.
    steps.append(("other reads", dump(other, root)))
    for label, data in steps:
        (out / f"{name}-{label.replace(' ', '-')}.json").write_text(json.dumps(data, indent=1, sort_keys=True))
    base = steps[0][1]
    result = {label: diff(base, data) for label, data in steps[1:]}
    result["config_parses_unchanged"] = all(data["config_parses_unchanged"] for _, data in steps)
    result["negative_control_detected"] = negative_control(seeder, root, steps[0][1], out / f"{name}-negative-control")
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--fallback", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    if any(args.out.iterdir()):
        raise SystemExit("--out must be empty")
    report = {
        "candidate-seeds": direction("candidate-seeds", args.candidate, args.fallback, args.out),
        "fallback-seeds": direction(
            "fallback-seeds", args.fallback, args.candidate, args.out, args.out / "fallback-fixtures"
        ),
    }
    (args.out / "report.json").write_text(json.dumps(report, indent=1))
    print(json.dumps(report, indent=1))
    clean = all(
        not v if isinstance(v, list) else v for r in report.values() for v in r.values()
    )
    sys.exit(0 if clean else 1)


if __name__ == "__main__":
    main()
