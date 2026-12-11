"""Loading/scroll measurement helper (redesign r2), used by loading-scroll.ps1.

seed <dir> <count>: one distinct PNG per fixture row under the runtime's disk-cache key.
<app.log> <marks.json>: per-phase summary of the "GPUI artwork placeholders" frame trace.

Opening is measured on the target visit only (the page shown when wheeling starts), from the
`open` mark taken just before the UIA invoke:
- target_page_ms: the target's first applied page (may have no rows yet);
- rows_ms: its first applied page with rows;
- registered_ms: the first frame after that with painted artwork and none missing, i.e. every
  painted thumbnail decoded and uploaded (it may still be fading in);
- complete_ms: the first such frame whose thumbnails have also finished fading in (logs
  without a `fading` field had no fade, so registration is completion there);
- revealed_ms / staged_frames: builds that stage a new page's first rows (LS-R2-002) log
  `staged=true` while those rows are laid out but hidden; such frames are not shown, so they
  never count as frames with missing art. Older logs have no staged frames.
A result that never happened before wheeling starts is null, with the reason in `missing`.
"""
import json, re, struct, sys, zlib
from datetime import datetime


def fnv1a(text):
    h = 0xCBF29CE484222325
    for b in text.encode():
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return f"{h:016x}"


def png(size, rgb, band):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    rows = b"".join(
        b"\0" + b"".join(bytes((255, 255, 255) if band <= x < band + 60 and 80 <= y < 140 else rgb) for x in range(size))
        for y in range(size)
    )
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 6)) + chunk(b"IEND", b""))


def seed(directory, count):
    urls = [f"https://i.ytimg.com/vi/p118art{i}/default.jpg" for i in range(count)]
    # The playlist header's thumbnail.
    urls.append("https://i.ytimg.com/vi/p112fixture/default.jpg")
    for i, url in enumerate(urls):
        rgb = bytes(((37 * i) % 256, (91 * i) % 256, (173 * i) % 256))
        with open(f"{directory}/{fnv1a(url)}.img", "wb") as f:
            f.write(png(226, rgb, i % 150))


FRAME = re.compile(r"^(\S+Z)\s.*GPUI artwork placeholders.*?missing=(\d+)(?: fading=(\d+))? painted=(\d+) offset=(-?[\d.]+)(?: staged=(true|false))?")
PAGE = re.compile(r"^(\S+Z)\s.*GPUI page applied visit=(\d+) .*?rows=(\d+)")


def stamp(text):
    return datetime.fromisoformat(text)


def ms(since, at):
    return round((at - since).total_seconds() * 1000) if at else None


def opening(frames, pages, start, end):
    """Time from `start` to the target visit's page, rows, registered and complete frames."""
    before = [p for p in pages if p[0] < end]
    out = {"target_visit": None, "target_page_ms": None, "rows_ms": None, "revealed_ms": None,
           "registered_ms": None, "complete_ms": None, "loading_frames": 0, "staged_frames": 0,
           "frames_missing_art_before_registered": 0}
    if not before:
        out["missing"] = "no page applied before wheeling"
        return out
    visit = before[-1][1]
    target = [p for p in before if p[1] == visit and p[0] >= start]
    out["target_visit"] = visit
    if not target:
        out["missing"] = "target page applied before the open mark"
        return out
    first = target[0][0]
    rows = next((p[0] for p in target if p[2] > 0), None)
    out["target_page_ms"] = ms(start, first)
    out["rows_ms"] = ms(start, rows)
    out["loading_frames"] = sum(1 for f in frames if first <= f[0] < (rows or end))
    if rows is None:
        out["missing"] = "target never applied rows before wheeling"
        return out
    after = [f for f in frames if rows <= f[0] < end and f[3]]
    out["staged_frames"] = sum(1 for f in after if f[5])
    shown = [f for f in after if not f[5]]
    out["revealed_ms"] = ms(start, shown[0][0] if shown else None)
    registered = next((f for f in shown if not f[1]), None)
    complete = next((f for f in shown if not f[1] and not f[2]), None)
    out["registered_ms"] = ms(start, registered and registered[0])
    out["complete_ms"] = ms(start, complete and complete[0])
    out["frames_missing_art_before_registered"] = sum(
        1 for f in shown if f[1] and (registered is None or f[0] < registered[0]))
    if registered is None:
        out["missing"] = "no fully registered frame before wheeling"
    elif complete is None:
        out["missing"] = "no fully faded-in frame before wheeling"
    return out


def summarize(log, marks):
    marks = {k: stamp(v) for k, v in json.load(open(marks, encoding="utf-8-sig")).items()}
    frames, pages = [], []
    for line in open(log, encoding="utf-8", errors="replace"):
        if m := FRAME.search(line):
            frames.append((stamp(m[1]), int(m[2]), int(m[3] or 0), int(m[4]), float(m[5]),
                           m[6] == "true"))
        elif m := PAGE.search(line):
            pages.append((stamp(m[1]), int(m[2]), int(m[3])))
    phases = {"open": ("open", "wheel-1"), "wheel_down": ("wheel-1", "wheel1"), "wheel_up": ("wheel1", "done")}
    out = {}
    for name, (a, b) in phases.items():
        part = [f for f in frames if marks[a] <= f[0] < marks[b]]
        jumps = [abs(y[4] - x[4]) for x, y in zip(part, part[1:]) if y[4] != x[4]]
        missing = [f for f in part if f[1] and f[3] and not f[5]]
        summary = {
            "frames": len(part),
            "frames_with_placeholders": len(missing),
            "placeholder_row_frames": sum(f[1] for f in missing),
            "moving_frames": len(jumps),
            "max_jump_px": round(max(jumps, default=0), 1),
            "median_jump_px": round(sorted(jumps)[len(jumps) // 2], 1) if jumps else 0,
        }
        if name == "open":
            summary.update(opening(frames, pages, marks[a], marks[b]))
        out[name] = summary
    print(json.dumps(out, indent=1))


if __name__ == "__main__":
    if sys.argv[1] == "seed":
        seed(sys.argv[2], int(sys.argv[3]))
    else:
        summarize(sys.argv[1], sys.argv[2])
