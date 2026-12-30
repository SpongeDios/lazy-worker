# /// script
# requires-python = ">=3.12,<3.15"
# dependencies = ["numpy==2.5.3", "onnxruntime==1.28.0"]
# ///
"""Optional test:speech experiment with the invented voices or the pinned public AMI pair."""

import argparse
import hashlib
import json
import tempfile
import urllib.request
from pathlib import Path

import numpy as np
import onnxruntime as ort

from data import SR, data_root, lock, sha256, to_pcm16, write_wav

BANK = Path(__file__).resolve().parents[3] / "scripts/voice-meeting"
MODELS = {
    "conv": ("welcomyou/convtasnet-libri2mix-16k-onnx/resolve/da50e0fa7789356790994bc898290134fef5d42d/convtasnet_16k.onnx",
             20_154_131, "22185d8e13bf5251c0eeab09e52099ac76c063cd9a5e5df1f5c242f535f6f151"),
    "moss": ("iazShadow/mossformer2-ss-16k-onnx/resolve/291614c7539242b840e9662f18f8b2d551255461/mossformer2_ss_16k.onnx",
             228_294_331, "4eee2e8b4bbff1f2af598755a9743b177f5852743abf3b7c0e807948df59e7ff"),
}

# Original turn indices, frozen before testing either model. Each set covers all ten pairs.
# Timed keeps their relative starts, sync aligns the starts, solo tests for damage to clear speech.
CASES = {
    "es": {
        "timed": [(3, 4), (32, 34), (12, 13), (16, 17), (57, 58), (33, 36), (9, 10), (28, 29), (18, 19), (23, 24)],
        "sync": [(1, 22), (8, 6), (13, 29), (47, 43), (9, 53), (42, 39), (33, 16), (0, 12), (28, 52), (26, 61)],
        "solo": [(4,), (58,), (57,), (41,), (30,)],
    },
    "en": {
        "timed": [(55, 56), (1, 2), (9, 10), (14, 16), (60, 61), (43, 44), (21, 23), (6, 7), (34, 35), (32, 33)],
        "sync": [(1, 25), (55, 57), (9, 32), (14, 45), (11, 60), (44, 29), (56, 63), (6, 43), (30, 21), (41, 19)],
        "solo": [(5,), (61,), (0,), (10,), (34,)],
    },
}


def session(model, weights):
    url, size, digest = MODELS[model]
    with (weights.open("rb") if weights else urllib.request.urlopen("https://huggingface.co/" + url, timeout=120)) as source:
        raw = source.read(size + 1)
    if len(raw) != size or hashlib.sha256(raw).hexdigest() != digest:
        raise ValueError("Unexpected separator weights")
    options = ort.SessionOptions()
    options.intra_op_num_threads = 4
    return ort.InferenceSession(raw, options, providers=["CPUExecutionProvider"])


def save(path, samples, text):
    pcm = np.rint(samples * 32768)
    if not np.isfinite(pcm).all() or pcm.max() > 32767 or pcm.min() < -32768:
        raise ValueError("Invalid or clipped audio")
    path.parent.mkdir(parents=True, exist_ok=True)
    write_wav(path.with_suffix(".wav"), pcm)
    path.with_suffix(".txt").write_text(text + "\n", encoding="utf-8")


def separate(engine, model, mix):
    # The MossFormer2 export needs 2048*k + 8 samples. Both exports have arbitrary output gain.
    padded = np.pad(mix, (0, (8 - len(mix)) % 2048)) if model == "moss" else mix
    out = engine.run(None, {engine.get_inputs()[0].name: padded[None, :]})[0][0, :, :len(mix)].astype(float)
    return out * np.sqrt(np.sum(mix.astype(float) ** 2) / np.sum(out ** 2))


def scores(ref, heard):
    """Scale-invariant signal-to-distortion ratios in dB for each possible channel pairing."""
    ref = ref - ref.mean(axis=1, keepdims=True)
    heard = heard - heard.mean(axis=1, keepdims=True)
    target = ((ref @ heard.T) / (ref ** 2).sum(axis=1, keepdims=True))[:, :, None] * ref[:, None, :]
    return 10 * np.log10(((target ** 2).sum(axis=2) + 1e-18) / (((heard - target) ** 2).sum(axis=2) + 1e-18))


def assignment(match):
    """Choose the output permutation for scoring only."""
    return max([(0, 1), (1, 0)], key=lambda p: sum(row[p[i]] for i, row in enumerate(match)))


def detected_pair(report):
    """Find an exchange with two overlapping speakers, allowing 600 ms gaps between turns."""
    runs = json.loads(report.read_text(encoding="utf-8"))["runs"]
    turns = next((r.get("pair_turns_ms") for r in runs if r["case"] == "mix-pair" and r["names"] == "Off"), None)
    groups, until = {}, {}
    for start, end, speaker in sorted(turns or []):
        if not 0 <= start < end <= 22_000:
            raise ValueError("Invalid mix-pair turn")
        if not until or start > max(until.values()) + 600:
            first, overlap, until = start, False, {}
        overlap |= any(other != speaker and stop > start for other, stop in until.items())
        until[speaker] = max(end, until.get(speaker, 0))
        groups[first] = (max(until.values()), len(until) == 2 and overlap)
    pairs = [(a, b) for a, (b, valid) in groups.items() if valid]
    if len(pairs) != 1:
        raise ValueError(f"Expected one detected pair in the public mix-pair test, got {len(pairs)}")
    a, b = pairs[0]
    print(f"Detected pair at {a}–{b} ms, keeping 200 ms of context")
    return slice(max(0, a - 200) * SR // 1000, (b + 200) * SR // 1000)


def public_pair(model, engine, folder, interval):
    # Rebuild the same mono call as voice_bench::cases::mix. Never open a recording named in a report.
    pins = {item["file"]: item for item in lock()["built"]}
    audio, text = (data_root() / name for name in ("en-ami.wav", "en-ami.turns.json"))
    for path in (audio, text):
        if path.stat().st_size != pins[path.name]["size"] or sha256(path) != pins[path.name]["sha256"]:
            raise ValueError(f"Unexpected public fixture: {path.name}")
    samples = to_pcm16(audio.read_bytes()).astype(float)
    tracks = np.zeros((3, 22 * SR))
    clips = [(851, 0), (118, 0), (505, 12)]
    for track, (start, at) in zip(tracks, clips):
        track[at * SR:(at + 10) * SR] = samples[start * SR:(start + 10) * SR] / 3
    mix = np.rint(tracks.sum(axis=0)[interval]).astype(np.float32) / 32768
    out = separate(engine, model, mix)
    # Only scoring sees the isolated sources. Keep the full references so a bad crop loses words.
    match = scores(tracks[:2, interval], out)
    order = assignment(match)
    turns = json.loads(text.read_text(encoding="utf-8"))
    refs = [" ".join(w for turn in turns for w, a, b in turn["words"] if start <= (a + b) / 2 < start + 10)
            for start, _ in clips[:2]]
    # A quiet track can fall below the app’s speech gate. Preserve the original run and compare
    # with a single gain derived from the mixture. The relative level of the two people stays fixed.
    gain = 10 ** (-3 / 20) / np.max(np.abs(mix))
    for root, scale in [(folder, 1.0), (folder / "leveled", gain)]:
        save(root / "mix" / "pair", mix * scale, " ".join(refs))
        for i, channel in enumerate(order):
            save(root / model / f"pair-{i}", out[channel] * scale, refs[i])


def run(model, engine, folder, lang):
    rows = json.loads((BANK / f"chaos-{lang}.json").read_text(encoding="utf-8"))
    bank = to_pcm16((BANK / f"chaos-{lang}.flac").read_bytes()).astype(np.float32) / 32768
    cuts = np.cumsum([r[2] * SR // 1000 for r in rows])
    assert cuts[-1] == len(bank)
    clips = np.split(bank, cuts[:-1])
    for style, cases in CASES[lang].items():
        root = folder / lang / style
        for ids in cases:
            tag = "".join(sorted(str(rows[i][1]) for i in ids))
            starts = [rows[i][0] if style == "timed" else 0 for i in ids]
            offsets = [(s - min(starts) + 200) * SR // 1000 for s in starts]
            refs = np.zeros((len(ids), max(o + len(clips[i]) for i, o in zip(ids, offsets)) + SR // 5), dtype=np.float32)
            for row, i, offset in zip(refs, ids, offsets):
                row[offset:offset + len(clips[i])] = clips[i]
            mix = refs.sum(axis=0)
            save(root / "mix" / tag, mix, " ".join(rows[i][3] for i in ids))
            out = separate(engine, model, mix)
            # Use clean tracks only for scoring and matching output channels to reference text.
            match = scores(refs.astype(float), out)
            order = assignment(match)
            for k, i in enumerate(ids):
                save(root / "clean" / f"{tag}-{k}", refs[k], rows[i][3])
                save(root / model / f"{tag}-{k}", out[order[k]], rows[i][3])
            if len(ids) == 2:
                gain = match[[0, 1], list(order)].mean() - scores(refs.astype(float), mix[None, :].astype(float)).mean()
                print(lang, style, tag, f"SI-SDR improvement {gain:+.2f} dB")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", choices=MODELS)
    parser.add_argument("--weights", type=Path, help="Local ONNX file instead of a temporary download")
    parser.add_argument("--ami-report", type=Path, help="Use the detected turns from test:voices mix-pair or overlap")
    args = parser.parse_args()
    interval = detected_pair(args.ami_report) if args.ami_report else None
    engine = session(args.model, args.weights)
    folder = Path(tempfile.mkdtemp(prefix="lw-pairs-"))
    if interval:
        public_pair(args.model, engine, folder, interval)
    else:
        for language in CASES:
            run(args.model, engine, folder, language)
    print("test:speech input folders under", folder)
