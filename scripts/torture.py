#!/usr/bin/env python3
"""Recognition torture test (Gate A Item 15 + speaker-sim A/B).

Generates 5s clips per song: clean, and speaker-simulated (bandpass
300-3400 Hz + echo + white noise, like a laptop speaker in a room).
Indexes a library with a given fp-cli binary, matches all clips against
it, and reports song accuracy + song-and-offset accuracy per clip kind.

Usage:
  python3 scripts/torture.py --binary ./target/release/fp-cli --label baseline
  python3 scripts/torture.py --binary /tmp/fp-cli-v2     --label 3peak
Clips are cached under --work (default /tmp/opencode/mazam-torture2);
each label gets a fresh library+store under --work/lib-<label>.
"""
import argparse, hashlib, math, random, re, subprocess, sys
from pathlib import Path

def _tag(p: Path) -> str:
    return hashlib.md5(str(p).encode()).hexdigest()[:6]

SR = 44100
SPEAKER_AF = "highpass=f=300,lowpass=f=3400,aecho=0.7:0.5:45:0.35"

def probe_duration(p: Path) -> float:
    out = subprocess.check_output(
        ["ffprobe", "-v", "error", "-show_entries", "format=duration",
         "-of", "csv=p=0", str(p)], text=True)
    return float(out.strip())

def extract(src: Path, start: float, dur: float, dst: Path, af: str | None = None):
    cmd = ["ffmpeg", "-y", "-v", "error", "-ss", f"{start:.3f}", "-i", str(src),
           "-t", f"{dur:.3f}", "-ac", "1", "-ar", str(SR)]
    if af:
        cmd += ["-af", af]
    cmd += [str(dst)]
    subprocess.run(cmd, check=True)

def add_noise(wav_path: Path, sigma_frac: float = 0.25, seed: int = 7):
    random.seed(seed)
    w = __import__("wave").open(str(wav_path)); n = w.getnframes()
    raw = w.readframes(n); w.close()
    samples = [int.from_bytes(raw[i:i+2], "little", signed=True) for i in range(0, len(raw), 2)]
    if not samples:
        return
    rms = math.sqrt(sum(s * s for s in samples) / len(samples))
    noisy = [max(-32767, min(32767, int(s + random.gauss(0, sigma_frac * rms)))) for s in samples]
    w = __import__("wave").open(str(wav_path), "wb")
    w.setnchannels(1); w.setsampwidth(2); w.setframerate(SR)
    w.writeframes(b"".join(s.to_bytes(2, "little", signed=True) for s in noisy)); w.close()

def build_lib(lib: Path, sources: list[Path]):
    lib.mkdir(parents=True, exist_ok=True)
    for i, src in enumerate(sources):
        link = lib / f"{i+1:02d}_{src.name}"
        if not link.exists():
            link.symlink_to(src.resolve())

def gen_clips(clips: Path, sources: list[Path], heldout: Path | None) -> dict[str, tuple[str | None, float]]:
    clips.mkdir(parents=True, exist_ok=True)
    truth: dict[str, tuple[str | None, float]] = {}
    for i, src in enumerate(sources):
        dur = probe_duration(src)
        off = min(30 + 7 * i, dur - 20)
        for kind, af, noise in [("clean5", None, False), ("speaker5", SPEAKER_AF, True)]:
            # Source-hash in the filename: pooled sources changed between
            # runs before, and stale cached clips silently mismatched truth.
            name = f"s{i+1:02d}-{_tag(src)}_{kind}.wav"
            dst = clips / name
            if not dst.exists():
                extract(src, off, 5, dst, af=af)
                if noise:
                    add_noise(dst)
            truth[name] = (src.name, off * 1000)
    # Negatives: held-out (unindexed) song + silence must return NO MATCH.
    if heldout is not None:
        for kind, af, noise in [("negclean5", None, False), ("negspeaker5", SPEAKER_AF, True)]:
            name = f"neg-{_tag(heldout)}_{kind}.wav"
            dst = clips / name
            if not dst.exists():
                extract(heldout, 60, 5, dst, af=af)
                if noise:
                    add_noise(dst)
            truth[name] = (None, 0)
    sil = clips / "silence.wav"
    if not sil.exists():
        subprocess.run(["ffmpeg", "-y", "-v", "error", "-f", "lavfi",
                        "-i", "anullsrc=r=44100:cl=mono", "-t", "5", str(sil)], check=True)
    truth["silence.wav"] = (None, 0)
    return truth

VERDICT = re.compile(
    r'^(?P<clip>\S+\.wav): (?P<verdict>MATCH|NO MATCH)'
    r'(?: .*?song=\d+ "(?P<title>.*)" offset_ms=(?P<off>-?[\d.]+) score=(?P<score>[\d.]+))?')

def evaluate(binary: Path, lib: Path, clips: Path, truth: dict, label: str) -> dict:
    names = sorted(truth)
    if not (lib / ".mazam").exists():
        subprocess.run([str(binary), str(lib), str(clips / names[0])],
                       capture_output=True, text=True, check=False)
    r = subprocess.run([str(binary), str(lib)] + [str(clips / n) for n in names],
                       capture_output=True, text=True)
    verdicts = {}
    for line in r.stdout.splitlines():
        m = VERDICT.match(line)
        if m:
            verdicts[m.group("clip")] = m.groupdict()
    groups: dict[str, list[int]] = {}
    song_ok = offset_ok = 0
    for name in names:
        kind = name.split("_", 1)[1].replace(".wav", "") if name.startswith("s") and name[1:3].isdigit() else "negative"
        exp_name, exp_ms = truth[name]
        v = verdicts.get(name)
        if exp_name is None:
            is_song = bool(v and v["verdict"] == "NO MATCH")
            is_full = is_song
        else:
            is_song = bool(v and v["verdict"] == "MATCH" and exp_name in (v["title"] or ""))
            is_full = bool(is_song and abs(float(v["off"]) - exp_ms) <= 300)
        g = groups.setdefault(kind, [0, 0, 0])
        g[2] += 1
        if is_song:
            song_ok += 1; g[0] += 1
        if is_full:
            offset_ok += 1; g[1] += 1
    total = len(names)
    parts = []
    for kind in sorted(groups):
        s, f, n = groups[kind]
        parts.append(f"{kind}: song {s}/{n}, song+offset {f}/{n}")
    store_line = r.stdout.splitlines()[0] if r.stdout else "(no stdout)"
    print(f"[{label}] {store_line}")
    print(f"[{label}] " + " | ".join(parts) + f" | overall song {song_ok}/{total}")
    return {"label": label, "song_ok": song_ok, "offset_ok": offset_ok, "total": total, "groups": groups}

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", required=True, type=Path)
    ap.add_argument("--label", required=True)
    ap.add_argument("--work", type=Path, default=Path("/tmp/opencode/mazam-torture2"))
    ap.add_argument("--src-dir", type=Path,
                    default=Path.home() / "Downloads/test-library")
    ap.add_argument("--count", type=int, default=15)
    args = ap.parse_args()

    pool = sorted(p for p in args.src_dir.rglob("*")
                  if p.is_file() and p.suffix.lower() in {".webm", ".mp3", ".flac", ".m4a", ".ogg", ".wav"})
    sources = pool[:args.count]
    heldout = pool[args.count] if len(pool) > args.count else None
    if len(sources) < args.count:
        sys.exit(f"found only {len(sources)} songs under {args.src_dir}")
    clips = args.work / "clips"
    truth = gen_clips(clips, sources, heldout)
    lib = args.work / f"lib-{args.label}"
    build_lib(lib, sources)
    evaluate(args.binary.resolve(), lib, clips, truth, args.label)

if __name__ == "__main__":
    main()
