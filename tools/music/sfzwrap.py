"""Wrapper SFZ files for sample libraries in <tools>/libs, built in the cache. Library files are
never edited.

A catalogue instrument whose source is "libs:<library>/<path to .sfz>" plays that file. When it also
has trim_db, sfz_overrides or keep_keys, build() writes a flattened copy into <cache>/sfz_wrap/:

* #include files are inlined and #define values filled in (sfizz rules: a define applies to the text
  after it, includes resolve from the root file's folder);
* sample paths keep working: default_path is made absolute (the library's own folder);
* keep_keys [36, 38, ...]: regions whose keys miss every listed key are dropped;
* trim_db {"38": -2.5}: each region on that key gets volume = its inherited volume + trim. A region
  spanning keys with different trims is split into one region per key;
* sfz_overrides [{"keys": [lo, hi], "vel": [lo, hi], "opcodes": {"amp_velcurve_63": 0.66}}]: opcodes
  appended to every region on those keys whose lovel-hivel layer overlaps "vel" (all keys / all
  layers when left out), so they win over the library's values. Used to fix velocity-layer jumps.
"""
from __future__ import annotations

import hashlib
import json
import os
import re
from pathlib import Path

from paths import CACHE, LIBS

WRAP_VERSION = 1
_HEADER = re.compile(r"<(\w+)>")
_OPCODE = re.compile(r"([A-Za-z0-9_$]+)=")
_NOTES = {"c": 0, "d": 2, "e": 4, "f": 5, "g": 7, "a": 9, "b": 11}


def lib_path(source: str) -> Path:
    """'libs:big_rusty_drums/Programs/02-basic.sfz' -> absolute path under LIBS."""
    if not source.startswith("libs:"):
        raise ValueError(f"not a library source: {source}")
    p = LIBS / source[5:]
    if not p.exists():
        raise FileNotFoundError(f"{p} is missing. Install the library: setup.py --libs {source[5:].split('/')[0]}")
    return p


def key_number(v: str) -> int:
    """SFZ key value: MIDI number or note name (c4 = 60, c#4, db4)."""
    v = v.strip().lower()
    if re.fullmatch(r"-?\d+", v):
        return int(v)
    m = re.fullmatch(r"([a-g])([#b]?)(-?\d+)", v)
    if not m:
        raise ValueError(f"bad key value '{v}'")
    n = _NOTES[m.group(1)] + {"#": 1, "b": -1, "": 0}[m.group(2)]
    return 12 * (int(m.group(3)) + 1) + n


def _strip_comments(text: str) -> str:
    text = re.sub(r"/\*.*?\*/", " ", text, flags=re.S)
    return "\n".join(line.split("//", 1)[0] for line in text.splitlines())


def flatten(root: Path) -> str:
    """Inline #include files and fill in #define values, in order."""
    defines: dict[str, str] = {}
    out: list[str] = []

    def walk(path: Path, depth=0):
        if depth > 32:
            raise RecursionError(f"#include nesting too deep at {path}")
        for line in _strip_comments(path.read_text(encoding="utf-8", errors="replace")).splitlines():
            s = line.strip()
            m = re.match(r'#define\s+(\$\w+)\s+(.*)$', s)
            if m:
                defines[m.group(1)] = _subst(m.group(2).strip(), defines)
                continue
            s = _subst(s, defines)
            m = re.match(r'#include\s+"([^"]+)"', s)
            if m:
                inc = root.parent / m.group(1)
                if not inc.exists():
                    inc = path.parent / m.group(1)
                walk(inc, depth + 1)
                continue
            out.append(s)

    walk(root)
    return "\n".join(out)


def _subst(s: str, defines: dict[str, str]) -> str:
    if "$" not in s:
        return s
    for k in sorted(defines, key=len, reverse=True):   # longest name first ($kick before $k)
        s = s.replace(k, defines[k])
    return s


def parse(text: str):
    """Flattened SFZ text -> [(header, [(opcode, value), ...])]. Values run to the next opcode, header
    or line end, so sample paths may hold spaces (as sfizz reads them)."""
    blocks = [("", [])]
    for line in text.splitlines():
        pos = 0
        while pos < len(line):
            h = _HEADER.search(line, pos)
            o = _OPCODE.search(line, pos)
            if h and (not o or h.start() < o.start()):
                blocks.append((h.group(1), []))
                pos = h.end()
                continue
            if not o:
                break
            nxt = [m.start() for m in (_HEADER.search(line, o.end()), _next_opcode(line, o.end())) if m is not None]
            end = min(nxt) if nxt else len(line)
            blocks[-1][1].append((o.group(1), line[o.end():end].strip()))
            pos = end
    return [b for b in blocks if b[0] or b[1]]


class _At:
    def __init__(self, i):
        self.i = i

    def start(self):
        return self.i


def _next_opcode(line, start):
    """Start of the next ' name=' after start (opcode names never hold spaces)."""
    m = re.compile(r"\s([A-Za-z0-9_$]+)=").search(line, start)
    return _At(m.start() + 1) if m else None


def _range(levels):
    """Key range from the nearest level that sets one: region, group, master, global."""
    for d in levels:
        if "lokey" in d or "hikey" in d or "key" in d:
            lo = key_number(d.get("lokey", d.get("key", "0")))
            hi = key_number(d.get("hikey", d.get("key", "127")))
            return lo, hi
    return 0, 127


def _inherited(levels, name, default="0"):
    for d in levels:
        if name in d:
            return d[name]
    return default


def _fmt(x: float) -> str:
    return f"{x:.3f}".rstrip("0").rstrip(".")


def transform(blocks, root_dir: Path, trim_db=None, overrides=None, keep_keys=None):
    """Apply keep_keys, trims and overrides to parsed blocks -> SFZ text."""
    trims = {int(k): float(v) for k, v in (trim_db or {}).items()}
    keep = set(int(k) for k in keep_keys) if keep_keys else None
    rules = [(tuple(r.get("keys", (0, 127))), tuple(r.get("vel", (0, 127))), r["opcodes"]) for r in (overrides or [])]
    root = root_dir.as_posix().rstrip("/") + "/"
    out = [f"<control>\ndefault_path={root}"]
    glob, master, group = {}, {}, {}
    for header, ops in blocks:
        d = dict(ops)
        if header == "control":
            ops = [(k, root + v if k == "default_path" and not re.match(r"[A-Za-z]:|/", v) else v) for k, v in ops]
            if "default_path" not in d:
                ops = [("default_path", root)] + ops
        elif header == "global":
            glob, master, group = d, {}, {}
        elif header == "master":
            master, group = d, {}
        elif header == "group":
            group = d
        if header != "region":
            out.append(_block(header, ops))
            continue
        levels = [d, group, master, glob]
        lo, hi = _range(levels)
        keys = range(max(lo, 0), min(hi, 127) + 1)
        if keep is not None:
            keys = [k for k in keys if k in keep]
            if not keys:
                continue
        vol = float(_inherited(levels, "volume"))
        vlo, vhi = int(_inherited(levels, "lovel", "0")), int(_inherited(levels, "hivel", "127"))
        pieces = []
        tset = {trims.get(k, 0.0) for k in keys}
        if len(tset) <= 1 and (keep is None or list(keys) == list(range(lo, hi + 1))):
            pieces.append((None, tset.pop() if tset else 0.0))
        else:
            pieces += [(k, trims.get(k, 0.0)) for k in keys]
        for k, t in pieces:
            extra = []
            if k is not None:
                extra += [("lokey", str(k)), ("hikey", str(k))]
                if "pitch_keycenter" not in d and "key" in d:
                    extra.append(("pitch_keycenter", d["key"]))
            if t:
                extra.append(("volume", _fmt(vol + t)))
            klo, khi = (k, k) if k is not None else (lo, hi)
            for (rlo, rhi), (wlo, whi), opc in rules:
                if klo <= rhi and khi >= rlo and vlo <= whi and vhi >= wlo:
                    extra += [(n, str(v)) for n, v in opc.items()]
            out.append(_block("region", ops + extra))
    return "\n".join(out) + "\n"


def _block(header, ops):
    lines = [f"<{header}>"] if header else []
    lines += [f"{k}={v}" for k, v in ops]
    return "\n".join(lines)


def needs_wrapper(spec) -> bool:
    return bool(spec.get("trim_db") or spec.get("sfz_overrides") or spec.get("keep_keys"))


def wrap_key(spec, src: Path) -> str:
    return hashlib.sha256(json.dumps([WRAP_VERSION, str(src), src.stat().st_mtime_ns, spec.get("trim_db"),
                                      spec.get("sfz_overrides"), spec.get("keep_keys")],
                                     sort_keys=True).encode()).hexdigest()[:16]


def build(spec, trims=True) -> Path:
    """Path sfizz should load for a libs: instrument. trims=False builds the wrapper without trim_db
    (the measuring tool measures raw levels; the check adds the trims)."""
    src = lib_path(spec["source"])
    s = dict(spec)
    if not trims:
        s.pop("trim_db", None)
    if not needs_wrapper(s):
        return src
    out = CACHE / "sfz_wrap" / f"{src.stem}_{wrap_key(s, src)}.sfz"
    if not out.exists():
        text = transform(parse(flatten(src)), src.parent, s.get("trim_db"), s.get("sfz_overrides"), s.get("keep_keys"))
        out.parent.mkdir(parents=True, exist_ok=True)
        tmp = out.with_name(f"{out.name}.{os.getpid()}.tmp")   # render workers may build the same file at once
        tmp.write_text(f"// generated by tools/music/sfzwrap.py from {src}\n" + text, encoding="utf-8")
        try:
            os.replace(tmp, out)
        except PermissionError:   # another process is replacing or reading it; the text is the same
            tmp.unlink(missing_ok=True)
            if not out.exists():
                raise
    return out
