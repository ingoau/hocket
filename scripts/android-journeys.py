#!/usr/bin/env python3
"""Times common Hocket actions on a device or emulator (a signed-in app, playback paused).

    scripts/android-journeys.py [-s serial] [-p package] [-n rounds] [--label name]

Each step taps an element found by text or content description (a uiautomator dump, taken before
the clock starts), then reads the app's frame stats (`dumpsys gfxinfo <pkg> framestats`):

  settle_ms  from the frame that handled the tap to the last frame before the screen went quiet
             (250 ms with no frame): the transition played and the content loaded
  frames     frames drawn for the step
  slow       frames that took longer than 32 ms to produce
  cpu_ms     CPU time the app process used during the step (utime + stime)

Prints a line per step per round and the median per step. Element texts are this app's defaults
(see ui/nav/Routes.kt and LibraryHub.kt); albums are picked by position in the grid.
"""
import argparse, re, statistics, subprocess, sys, time, xml.etree.ElementTree as ET

ap = argparse.ArgumentParser()
ap.add_argument("-s", "--serial"); ap.add_argument("-p", "--package", default="app.hocket")
ap.add_argument("-n", "--rounds", type=int, default=5); ap.add_argument("--label", default="run")
ap.add_argument("--wait", type=float, default=3.0, help="seconds to let each step settle")
args = ap.parse_args()
ADB = ["adb"] + (["-s", args.serial] if args.serial else [])
PKG = args.package


def sh(cmd: str) -> str:
    return subprocess.run(ADB + ["shell", cmd], capture_output=True, text=True).stdout


def dump():
    for _ in range(5):
        out = sh("uiautomator dump /sdcard/ui.xml >/dev/null 2>&1; cat /sdcard/ui.xml")
        i = out.find("<?xml")
        if i >= 0:
            try:
                return ET.fromstring(out[i:])
            except ET.ParseError:
                pass
        time.sleep(0.5)
    raise RuntimeError("uiautomator dump failed")


def find(pred, nth=0):
    nodes = [n for n in dump().iter("node") if n.get("package") == PKG and pred(n)]
    if len(nodes) <= nth:
        return None
    x1, y1, x2, y2 = map(int, re.findall(r"\d+", nodes[nth].get("bounds")))
    return (x1 + x2) // 2, (y1 + y2) // 2


def by_label(label):
    return lambda n: n.get("text") == label or n.get("content-desc") == label


def pid():
    return sh(f"pidof {PKG}").split()[0]


def cpu_ticks(p):
    f = sh(f"cat /proc/{p}/stat").rsplit(")", 1)[1].split()
    return int(f[11]) + int(f[12])  # utime, stime (fields 14, 15)


def framestats():
    out = sh(f"dumpsys gfxinfo {PKG} framestats")
    rows, header = [], None
    for line in out.splitlines():
        if line.startswith("Flags,"):
            header = line.rstrip(",").split(",")
            continue
        if header and line and line[0].isdigit() and "," in line:
            vals = line.rstrip(",").split(",")
            if len(vals) >= len(header):
                rows.append(dict(zip(header, map(int, vals[: len(header)]))))
        elif header and line.startswith("---"):
            header = None
    return [r for r in rows if r.get("Flags", 1) == 0]


def step(name, target):
    if target is None:
        print(f"  {name}: target not found", file=sys.stderr)
        return None
    sh(f"dumpsys gfxinfo {PKG} reset")
    p = pid()
    t0 = cpu_ticks(p)
    sh(f"input tap {target[0]} {target[1]}")
    time.sleep(args.wait)
    t1 = cpu_ticks(p)
    rows = framestats()
    inputs = [r for r in rows if r.get("HandleInputStart", 0) > 0 or r.get("InputEventId", 0) > 0]
    if not rows:
        return dict(settle_ms=0, frames=0, slow=0, cpu_ms=(t1 - t0) * 10)
    return burst(rows, inputs, t1 - t0)


def burst(rows, inputs, ticks):
    """The frames from the tap up to the first quiet gap (GAP_NS with nothing drawn): later frames are
    a blinking cursor or an auto-advancing carousel, not this step."""
    rows = sorted(rows, key=lambda r: r["IntendedVsync"])
    start = min(r["IntendedVsync"] for r in (inputs or rows))
    rows = [r for r in rows if r["IntendedVsync"] >= start]
    end, kept = start, []
    for r in rows:
        if kept and r["IntendedVsync"] - end > GAP_NS:
            break
        kept.append(r)
        end = max(end, r["FrameCompleted"])
    slow = sum(1 for r in kept if (r["FrameCompleted"] - r["IntendedVsync"]) > 32_000_000)
    return dict(settle_ms=round((end - start) / 1e6), frames=len(kept), slow=slow, cpu_ms=ticks * 10)


GAP_NS = 250_000_000


def back():
    sh("input keyevent KEYCODE_BACK"); time.sleep(1.5)


results = {}


def record(name, r):
    if r:
        results.setdefault(name, []).append(r)
        print(f"  {name:16} settle={r['settle_ms']:5} ms frames={r['frames']:3} slow={r['slow']:3} cpu={r['cpu_ms']:5} ms")


print(f"# {args.label} rounds={args.rounds} ({time.strftime('%Y-%m-%dT%H:%M:%S')})")
for rnd in range(args.rounds):
    print(f"round {rnd + 1}")
    # Start from Home each round.
    record("tab_home", step("tab_home", find(by_label("Home"))))
    time.sleep(1)
    record("tab_library", step("tab_library", find(by_label("Library"))))
    time.sleep(1)
    record("open_albums", step("open_albums", find(by_label("Albums"))))
    time.sleep(1)
    # The nth album card (content description "Album <title> by <artist>").
    cards = [n for n in dump().iter("node") if n.get("package") == PKG and (n.get("content-desc") or "").startswith("Album ")]
    tgt = None
    if cards:
        x1, y1, x2, y2 = map(int, re.findall(r"\d+", cards[rnd % min(len(cards), 4)].get("bounds")))
        tgt = ((x1 + x2) // 2, (y1 + y2) // 2)
    record("open_album", step("open_album", tgt))
    time.sleep(1)
    sh("input swipe 360 1200 360 400 300"); time.sleep(1)
    sh(f"dumpsys gfxinfo {PKG} reset")
    p = pid(); t0 = cpu_ticks(p)
    sh("input swipe 360 1200 360 300 200"); time.sleep(2)
    rows = framestats(); t1 = cpu_ticks(p)
    if rows:
        record("scroll_album", burst(rows, [], t1 - t0))
    back(); back()
    record("tab_search", step("tab_search", find(by_label("Search"))))
    time.sleep(1)
    # Typing a query (the field has focus): from the first key to the results settling.
    sh(f"dumpsys gfxinfo {PKG} reset")
    p = pid(); t0 = cpu_ticks(p)
    sh("input text " + ["love", "night", "the", "blue", "girl"][rnd % 5])
    time.sleep(args.wait)
    rows = framestats(); t1 = cpu_ticks(p)
    if rows:
        record("search_type", burst(rows, [], t1 - t0))
    sh("input keyevent KEYCODE_MOVE_END")
    for _ in range(6):
        sh("input keyevent KEYCODE_DEL")
    sh("input keyevent KEYCODE_BACK"); time.sleep(1)  # the search field takes focus: close the keyboard
    record("tab_home2", step("tab_home2", find(by_label("Home"))))
    time.sleep(1)

print("median")
for name, rs in results.items():
    med = {k: statistics.median(r[k] for r in rs) for k in rs[0]}
    print(f"  {name:16} settle={med['settle_ms']:7.0f} ms frames={med['frames']:5.0f} slow={med['slow']:4.0f} cpu={med['cpu_ms']:6.0f} ms")
