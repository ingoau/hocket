#!/usr/bin/env python3
"""Create an offline A/B player from two mixlab batch output directories.

Usage: python3 scripts/automix-review.py pairs.txt before after corpus review.html
Requires ffmpeg. Keep the output private: it contains both sets of audio.
"""
import argparse
import array
import base64
import json
from pathlib import Path
import subprocess
import sys


def record(corpus, track):
    path = next(corpus.glob(f"{track}.*.automix.json"))
    return json.loads(path.read_text())["record"]


def audio(wav, start, length, *options):
    return subprocess.check_output([
        "ffmpeg", "-nostdin", "-v", "error", "-threads", "1", "-filter_threads", "1",
        "-ss", str(start), "-i", str(wav),
        "-t", str(length), "-vn", *options, "pipe:1",
    ])


def version(folder, name, a, b):
    plan = json.loads((folder / f"{name}.plan.json").read_text())
    duration = plan["tailLenMs"] - plan["incomingAtMs"]
    entry = plan["tailStartMs"] + plan["incomingAtMs"]
    pre = min(entry, max(30000, plan["incomingAtMs"]))
    lead = min(9000, pre)
    length = (lead + duration + 9000) / 1000
    start = (pre - lead) / 1000
    wav = folder / f"{name}.wav"
    mp3 = audio(wav, start, length, "-ar", "44100", "-b:a", "192k", "-f", "mp3")
    samples = array.array("h", audio(wav, start, length, "-ac", "1", "-ar", "8000", "-f", "s16le"))
    if sys.byteorder != "little":
        samples.byteswap()
    peaks = [max(map(abs, samples[i:i+200])) // 128 for i in range(0, len(samples), 200)]

    def source(t):
        # Integrate the linear speed ramp, then the constant overlap ratio.
        t += plan["incomingAtMs"] - lead
        ramp = plan.get("tempo")
        if t > 0 and ramp and ramp["rampMs"]:
            m = min(t, ramp["rampMs"])
            t += (ramp["ratioEnd"] - 1) * (m*m/(2*ramp["rampMs"]) + t-m)
        return round(plan["tailStartMs"] + t)

    def overlays(r, side, position, lo, hi):
        bands = r[side + "Bands"]
        voice = r[side + "Vocals"]
        rows = []
        grid = iter(r["beatsMs"])
        beat = next(grid, None)
        for t in range(lo, hi, 100):
            loc = position(t)
            while beat is not None and beat < loc:
                beat = next(grid, None)
            tick = beat is not None and beat < position(t+100)
            i = (loc - bands["startMs"]) // 100
            j = (loc - voice["startMs"]) // max(1, voice["hopMs"])
            rows.append([t, 2 if tick and beat in r["downbeatsMs"] else int(tick),
                         voice["voice"][j] if 0 <= j < len(voice["voice"]) else 0,
                         *[bands[k][i] if 0 <= i < len(bands[k]) else -80 for k in ("bass", "mid", "air")]])
        return rows

    info = folder / f"{name}.candidates.json"
    choices = json.loads(info.read_text()) if info.exists() else []
    return dict(audio=base64.b64encode(mp3).decode(), peaks=peaks, length=length,
                handover=(lead+plan["handoverMs"]-plan["incomingAtMs"])/1000,
                entry=lead/1000, overlap=duration/1000, plan=plan, choices=choices,
                a=overlays(a, "tail", source, 0, lead+duration),
                b=overlays(b, "head", lambda t: t-lead+plan["incomingFromMs"], lead, round(length*1000)))


def previous_take(last, title, compare_styles):
    if not last:
        return None
    if not compare_styles:
        return last["mixes"][1] if last["title"] == title else None
    style, _, songs = title.partition(" · ")
    if last["title"].split(" · ", 1)[-1] != (songs or title):
        return None
    labels = last.get("labels")
    if labels:
        return last["mixes"][labels.index(style)] if style in labels else None
    # Older, unlabelled rounds always put the new take in slot B.
    return last["mixes"][1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ["pairs", "before", "after", "corpus", "output"]:
        parser.add_argument(key, type=Path)
    parser.add_argument("--previous-player", type=Path,
                        help="Use the previous take for matching pairs, matching the style when labelled.")
    takes = parser.add_mutually_exclusive_group()
    takes.add_argument("--subtle", action="store_true",
                       help="Use Subtle renders for A and keep any previous player as a third take.")
    takes.add_argument("--dj", type=Path,
                       help="Offer an extra DJ take for pairs rendered in this directory.")
    parser.add_argument("--compare-styles", action="store_true",
                        help="Compare fresh Seamless/DJ renders directly, prepending a previous take when available.")
    args = parser.parse_args()
    if args.compare_styles and not args.dj:
        parser.error("--compare-styles needs --dj")
    previous = {}
    if args.previous_player:
        _, marker, source = args.previous_player.read_text().partition("const rows=")
        if not marker:
            parser.error("Expected a Hocket AutoMix review player")
        prior, _ = json.JSONDecoder().raw_decode(source)
        previous = {row["id"]: row for row in prior}
    rows = []
    for line in args.pairs.read_text().splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        left, right, *label = line.split()
        name = f"{left}_{right}"
        a, b = record(args.corpus, left), record(args.corpus, right)
        title = " ".join(label) or f"{left} → {right}"
        prior = previous_take(previous.get(name), title, args.compare_styles)
        dj = bool(args.dj and (args.dj / f"{name}.plan.json").exists())
        after = version(args.after, name, a, b)
        labels = None
        if args.compare_styles:
            style = title.partition(" · ")[0]
            title = title.split(" · ", 1)[-1]
            mixes, labels = [after], [style]
            if prior:
                mixes.insert(0, prior)
                labels.insert(0, "Last round")
            elif not dj:
                mixes.insert(0, version(args.before, name, a, b))
                labels.insert(0, "Before")
            if dj:
                mixes.append(version(args.dj, name, a, b))
                labels.append("DJ")
        else:
            before = prior if prior and not args.subtle else version(args.before, name, a, b)
            mixes = [before, after]
            if args.subtle and prior:
                mixes.append(prior)
            elif dj:
                mixes.append(version(args.dj, name, a, b))
        rows.append(dict(id=name, title=title, ending=a["ending"], subtle=args.subtle,
                         dj=dj, labels=labels, mixes=mixes))
    if not rows:
        parser.error("No pairs to compare")
    template = Path(__file__).with_name("automix-review.html").read_text()
    args.output.write_text(template.replace("/*PAIRS*/", json.dumps(rows, separators=(",", ":")).replace("<", r"\u003c")))


if __name__ == "__main__":
    main()
