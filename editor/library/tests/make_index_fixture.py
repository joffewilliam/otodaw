"""Builds index_expected.json: Python reference output for editor/library/src/index.rs, discover.rs, catalogue.rs.

Run with the music venv python:
    "D:/New folder/tools/music/venv/Scripts/python.exe" editor/library/tests/make_index_fixture.py

Makes a small synthetic library in a temp folder (files with made-up bytes, no real audio), gives every file a
measurement through a pre-seeded index (so nothing is decoded), runs `library.build_index` on it, and stores the
folder spec, the measurements and the index it wrote. Absolute paths are written as <ROOT>; the 4-hex suffix of
a colliding id depends on the absolute path, so it is written as <H>.
"""
import hashlib
import json
import os
import re
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "music" / "daw"))
sys.path.insert(0, str(ROOT / "tools" / "music"))
import library as L  # noqa: E402

OUT = Path(__file__).resolve().parent / "index_expected.json"


def m_for(centroid=1000.0, length=0.4, **kw):
    m = {"sr": 44100, "ch": 1, "frames": int(length * 44100), "length_s": length, "peak_db": -3.0, "rms_db": -12.0, "loudness": -14.0,
         "width": 0.0, "stereo": "mono", "tail_s": 0.2, "centroid_hz": centroid, "f0_midi": None, "f0_conf": 0.0, "chroma_root": None,
         "chroma_mode": None, "chroma_conf": 0.0, "bpm": None, "bpm_bars": None, "bpm_conf": 0.0, "bpm_how": None}
    m.update(kw)
    return m


# relative path (from the temp root) -> (file content, measurements)
FILES = {}
for i in range(1, 14):                                         # 13 kicks: enough for the brightness words
    FILES[f"libs/alpha/Kicks/Kick {i:02d}.wav"] = (f"kick {i}", m_for(100 + 40 * i, 0.3 + 0.01 * i, stereo="stereo" if i % 3 == 0 else "mono", width=0.4 if i % 3 == 0 else 0.0))
FILES.update({
    "libs/alpha/Loops/Funk Loop 120 bpm.wav": ("funk", m_for(2500, 4.0, bpm=120.0, bpm_bars=2, bpm_conf=0.9, bpm_how="bars+onset")),
    "libs/alpha/Bass/Bass C#2.wav": ("bass", m_for(300, 1.2, f0_midi=37.1, f0_conf=0.9)),
    "libs/alpha/Snares/Snare A.wav": ("snare one", m_for(3000, 0.2)),
    "libs/alpha/Snares/snare_a.wav": ("snare two", m_for(3200, 0.2)),   # same readable id as the line above
    "libs/alpha/Zap.wav": ("zap", m_for(5000, 0.5)),
    "libs/alpha/apple.wav": ("apple", m_for(900, 0.5)),
    "libs/alpha/Product demo.wav": ("demo", m_for()),
    "libs/alpha/Upper.WAV": ("upper", m_for(4000, 0.1)),
    "libs/alpha/Broken.wav": ("broken", {"error": "could not read the file"}),
    "libs/alpha/.hidden/Secret.wav": ("secret", m_for()),
    "libs/alpha/__MACOSX/Junk.wav": ("junk", m_for()),
    "libs/alpha/.dot.wav": ("dot", m_for()),
    "libs/alpha/notes.txt": ("notes", None),
    "libs/akir/ir.wav": ("ir", m_for()),                          # an excluded library
    "libs/sfzlib/inst.sfz": ("<region>", None),                  # an SFZ instrument: skipped
    "libs/sfzlib/a.wav": ("a", m_for()),
    "libs/mck_drum_machines/TR8/Kick.wav": ("tr8", m_for(200, 0.3)),
    "libs/mck_drum_machines/Other/Skipped.wav": ("other", m_for()),
    "libs/mck_drum_machines/Root.wav": ("root", m_for()),
    "libs/edmprod/foley/Hits/thud.wav": ("same bytes", m_for(150, 0.5)),
    "libs/edmprod/edm_starter/Foley/Hits/thud.wav": ("same bytes", m_for(150, 0.5)),
    "libs/edmprod/edm_starter/Synth/Lead D.wav": ("lead", m_for(2000, 1.0, f0_midi=62.2, f0_conf=0.8)),
    "libs/zeta/Pads/Warm Pad.wav": ("pad", m_for(800, 6.0, chroma_root=9, chroma_mode="minor", chroma_conf=0.7)),
    "sf1/My Loops/loop one 100 bpm.wav": ("sf1", m_for(1500, 3.0)),
    "sf1/My Loops/sub/Clap.wav": ("sf1 clap", m_for(2200, 0.2)),
    "sf2/My Loops/other.wav": ("sf2", m_for(1000, 0.5)),
})
SAMPLE_FOLDERS = ["sf1/My Loops", "missing/Nope", "sf2/My Loops"]
LOCK = {"libraries": [{"name": "alpha", "ai_ok": False, "licence": "CC0", "redistribute": True}, {"name": "zeta", "redistribute": False},
                      {"name": "edmprod_foley", "ai_ok": True, "licence": "EDMProd"}]}
CAT_MAIN = {"_doc": "x", "instruments": {
    "drumkit": {"engine": "sfizz", "source": "s", "licence": "l", "use": "drums (GM map: 36 kick)", "range": [36, 82], "test_note": 38, "pitched": False, "gain_db": 0.0},
    "tuba": {"engine": "sfizz", "source": "s", "licence": "l", "use": "brass (tuba) low", "range": [30, 60], "test_note": 41, "pitched": True, "gain_db": 0.0, "library": "war_tuba"}}}
CAT_GROUP = {"keys.json": {"instruments": {
    "grand_piano": {"engine": "sfizz", "source": "s", "licence": "l", "use": "keys (grand piano)", "key_range": [21, 108], "test_note": 60, "pitched": True, "gain_db": 0.0}}}}


def main():
    tmp = Path(tempfile.mkdtemp(prefix="index-fixture-")).resolve()
    for rel, (content, _) in FILES.items():
        p = tmp / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf-8")
    (tmp / "sf2").mkdir(exist_ok=True)
    (tmp / "music").mkdir()
    (tmp / "music" / "assets.lock.json").write_text(json.dumps(LOCK), encoding="utf-8")
    (tmp / "music" / "instruments.json").write_text(json.dumps(CAT_MAIN), encoding="utf-8")
    (tmp / "music" / "instruments.d").mkdir()
    for name, doc in CAT_GROUP.items():
        (tmp / "music" / "instruments.d" / name).write_text(json.dumps(doc), encoding="utf-8")
    # every file has a stored measurement, so the build decodes nothing
    seeded = {}
    for rel, (_, m) in FILES.items():
        if m is not None:
            st = (tmp / rel).stat()
            seeded[(tmp / rel).as_posix()] = {"size": st.st_size, "mtime_ns": st.st_mtime_ns, "m": m}
    L.LIBS = tmp / "libs"
    L.CACHE = tmp / "cache"
    L.INDEX_PATH = L.CACHE / "library_index.json"
    L.SAMPLE_FOLDERS = [str(tmp / p) for p in SAMPLE_FOLDERS]
    L.MUSIC = tmp / "music"
    L.CACHE.mkdir()
    L.INDEX_PATH.write_text(json.dumps({"version": 1, "analysis_version": L.ANALYSIS_VERSION, "files": seeded}), encoding="utf-8")
    import catalogue
    real_load = catalogue.load_catalogue
    catalogue.load_catalogue = lambda: real_load(tmp / "music" / "instruments.json", tmp / "music" / "instruments.d")
    out = L.build_index(workers=1, full=False, log=lambda *a: None)

    # colliding ids carry a hash of the absolute path: write <H> instead
    renamed = []
    for sid, rec in out["samples"].items():
        if rec.get("path") and sid.endswith("_" + hashlib.sha1(rec["path"].encode()).hexdigest()[:4]):
            rec["id"] = sid[:-4] + "<H>"
            renamed.append(rec["id"])
    out["samples"] = list(out["samples"].values())          # a list: two ids can be the same text before <H> is filled in
    root = tmp.as_posix()
    exp = json.loads(json.dumps(out).replace(root, "<ROOT>"))
    exp.pop("built")
    exp.pop("libs")
    for f in exp["files"].values():
        f.pop("mtime_ns")
    spec = {"files": {rel: {"content": c, "m": m} for rel, (c, m) in FILES.items()}, "sample_folders": SAMPLE_FOLDERS, "empty_dirs": ["sf2"],
            "lock": LOCK, "catalogue_main": CAT_MAIN, "catalogue_group": CAT_GROUP, "expected": exp}
    OUT.write_text(json.dumps(spec, indent=1), encoding="utf-8")
    print(f"wrote {OUT}: {len(exp['files'])} files, {len(exp['samples'])} samples, {len(exp['errors'])} errors, skipped {sorted(exp['skipped_libs'])}")
    print("collision ids:", sorted(renamed))


if __name__ == "__main__":
    main()
