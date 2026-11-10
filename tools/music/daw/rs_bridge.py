"""The audio and library side of `daw-rs`, served by the Python tools until the Rust engine takes over.

    python tools/music/daw/rs_bridge.py

Reads one JSON request per line on stdin and writes one JSON reply per line on stdout. A request
is {"op": ..., "song": <song file text>, "path": <song file path>, ...}; a reply is
{"ok": <result>} or {"err": "user" | "internal", "msg": <text>}. "user" errors are the ones
commands.py shows with the command's usage (ValueError, KeyError, FileNotFoundError, SongError);
"internal" ones read "<Type>: <message> (at <file>:<line>)".

The ops are the seams of editor/model (src/seams.rs): build, root_midi, chroma_key, write_wav
(SampleBuilder); render, sounding, measure (Renderer); lib_parse_query, lib_search, lib_table,
lib_get, lib_ids (Library). One memory cache of built samples and tracks is shared by every
request, as one commands.py Session shares it between its commands.

Floats that JSON can't hold (NaN, infinities) are sent as {"__float__": "nan" | "inf" | "-inf"}.
"""
import json
import math
import os
import sys
import time
import traceback
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path[:] = [p for p in sys.path if Path(p or ".").resolve() != HERE]   # daw/ is a package, not a path
sys.path.insert(0, str(HERE.parent))

from daw.song import Song, SongError  # noqa: E402

DISK_CACHE = os.environ.get("RS_BRIDGE_DISK_CACHE", "1") != "0"
_MEM = {"mem": None, "emem": None}
_SONG = {"text": None, "path": None, "song": None}


def song_of(req) -> Song:
    if _SONG["text"] != req["song"] or _SONG["path"] != req["path"]:
        _SONG.update(text=req["song"], path=req["path"], song=Song.loads(req["song"], Path(req["path"])))
        _SONG["song"].path = Path(req["path"])
    return _SONG["song"]


def renderer(song):
    from daw.render import Renderer
    r = Renderer(song, disk_cache=DISK_CACHE)
    if _MEM["mem"] is None:
        _MEM["mem"], _MEM["emem"] = r.mem, r.editor.mem
    else:
        r.mem, r.editor.mem = _MEM["mem"], _MEM["emem"]
    return r


def peak_db(x) -> float:
    import numpy as np
    return float(20 * np.log10(max(float(np.abs(x).max()), 1e-12)))


# ---------------------------------------------------------------- SampleBuilder
def op_build(req):
    song = song_of(req)
    r = renderer(song)
    name = req["name"]
    t0 = time.time()
    smp = r.editor.get(name)
    took = time.time() - t0
    full = r.editor.get(name.split(".")[0])
    return {"sr": int(smp.sr), "frames": int(smp.x.shape[1]), "peak_db": peak_db(smp.x),
            "slices": [[int(a), int(b)] for a, b in full.slices] if "." not in name else [], "build_s": took}


def op_root_midi(req):
    from daw.edit import measure_root
    smp = renderer(song_of(req)).editor.get(req["name"])
    root = measure_root(smp.x, smp.sr)
    return None if root is None else float(root)


def op_chroma_key(req):
    from daw.sample_analysis import chroma_key
    smp = renderer(song_of(req)).editor.get(req["name"])
    pc, mode, corr = chroma_key(smp.x.mean(axis=0), smp.sr)
    return {"pc": None if pc is None else int(pc), "mode": str(mode), "corr": float(corr)}


def op_write_wav(req):
    import soundfile as sf
    smp = renderer(song_of(req)).editor.get(req["name"])
    sf.write(req["out"], smp.x.T, smp.sr, subtype="PCM_24")
    return None


def op_write_wav32(req):
    """The built sample as a 32-bit float WAV: what the Rust renderer reads (nothing is rounded)."""
    import soundfile as sf
    smp = renderer(song_of(req)).editor.get(req["name"])
    sf.write(req["out"], smp.x.T, smp.sr, subtype="FLOAT")
    return None


# ---------------------------------------------------------------- Renderer
def op_render(req):
    song = song_of(req)
    first, last = req["first"], req["last"]
    r = renderer(song).render((first, last), stems=req["stems"])
    f = Path(req["out"])
    r.write(f, mp3=req["mp3"])
    if req["stems"]:
        import soundfile as sf
        d = f.parent / f"{f.stem}_stems"
        d.mkdir(parents=True, exist_ok=True)
        for n, x in r.stems.items():
            sf.write(str(d / f"{n}.wav"), x.T, r.sr, subtype="PCM_24")
    m = r.master
    return {"audio_s": r.audio.shape[1] / r.sr, "took_s": r.seconds,
            "premaster_lufs": r.premaster_lufs, "premaster_peak": r.premaster_peak,
            "master_gain_db": m["gain_db"], "limiter_gr_db": m["limiter_gr_db"], "clip_over_db": m["clip_over_db"],
            "clipped_samples_pct": m["clipped_samples_pct"], "target_lufs": m["target_lufs"],
            "lufs": r.lufs, "true_peak": r.true_peak, "bars": [[b["bar"], b["rms_db"]] for b in r.bars]}


def op_sounding(req):
    import numpy as np
    song = song_of(req)
    first, last, floor_db = req["first"], req["last"], req["floor_db"]
    r = renderer(song).render((first, last), stems=True, master=False, levels=False)
    n = int(round(song.bar_s * r.sr))
    out = []
    for t in song.tracks:
        if t.kind != "track":
            continue
        x = r.stems.get(t.name)
        row = []
        for i in range(last - first + 1):
            seg = x[:, i * n:(i + 1) * n].astype(np.float64) if x is not None else np.zeros((2, 1))
            rms = 10 * np.log10(max(float((seg ** 2).mean()) if seg.size else 0.0, 1e-24))
            row.append(bool(rms > floor_db))
        out.append([t.name, row])
    return out


def op_measure(req):
    from daw import measure as M
    song = song_of(req)
    return M.measure(song, (req["first"], req["last"]), renderer=renderer(song)).lines()


# ---------------------------------------------------------------- Library
def op_lib_parse_query(req):
    from daw import library as L
    return L.parse_cli_query(req["args"])


def op_lib_search(req):
    from daw import library as L
    return L.search(**req["query"])


def op_lib_table(req):
    from daw import library as L
    return L.table(req["rows"], show_tune=req["show_tune"])


def op_lib_get(req):
    from daw import library as L
    return L.get(req["id"])


def op_lib_ids(req):
    from daw import library as L
    return list(L._index()["samples"])


OPS = {k[3:]: v for k, v in globals().items() if k.startswith("op_")}


# ---------------------------------------------------------------- the loop
def plain(v):
    """JSON-safe copy: NaN and infinities as {"__float__": ...}, tuples as lists, numpy scalars as numbers."""
    if isinstance(v, bool) or v is None or isinstance(v, (int, str)):
        return v
    if isinstance(v, float):
        if math.isnan(v):
            return {"__float__": "nan"}
        if math.isinf(v):
            return {"__float__": "inf" if v > 0 else "-inf"}
        return v
    if isinstance(v, dict):
        return {str(k): plain(x) for k, x in v.items()}
    if isinstance(v, (list, tuple)):
        return [plain(x) for x in v]
    if hasattr(v, "item"):
        return plain(v.item())
    return str(v)


def unplain(d):
    """{"__float__": "nan"} from daw-rs -> float('nan')."""
    if len(d) == 1 and "__float__" in d:
        return float(d["__float__"])
    return d


def answer(req) -> dict:
    fn = OPS.get(req.get("op"))
    if fn is None:
        return {"err": "internal", "msg": f"ValueError: no bridge op {req.get('op')!r} (at rs_bridge.py)"}
    try:
        return {"ok": plain(fn(req))}
    except KeyError as e:
        return {"err": "user", "msg": e.args[0] if e.args else str(e)}
    except (SongError, ValueError, FileNotFoundError) as e:
        return {"err": "user", "msg": str(e)}
    except Exception as e:
        tb = traceback.extract_tb(e.__traceback__)[-1]
        return {"err": "internal", "msg": f"{type(e).__name__}: {e} (at {Path(tb.filename).name}:{tb.lineno})"}


def main():
    sys.stdin.reconfigure(encoding="utf-8")
    out = sys.stdout
    sys.stdout = sys.stderr              # anything the tools print goes to stderr, not into the replies
    for line in sys.stdin:
        if not line.strip():
            continue
        rep = answer(json.loads(line, object_hook=unplain))
        out.write(json.dumps(rep, ensure_ascii=True) + "\n")
        out.flush()


if __name__ == "__main__":
    main()
