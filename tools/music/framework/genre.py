"""Load a genre research file (docs/music_research/genres/<id>.toml) with its parent chain and an
optional blend.

Parent chain: [meta] parent names the parent genre. For every section the child marks
`shared_with_parent = true`, the parent's section is the base and the child's keys win. A parent
with no file yet (dubstep, bass_music) is skipped and logged.

Blend ({with, amount}): weighted lists (lists of tables with a `weight`) get the other genre's items
added at `amount` of the weight (this genre's items keep 1 - amount); ranges ({min, max, common})
move `amount` of the way toward the other genre's range. A blend genre with no file is logged and
skipped.
"""
from __future__ import annotations

import copy
import sys
import tomllib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

GENRE_DIR = Path(__file__).resolve().parents[3] / "docs" / "music_research" / "genres"
TREE_FILE = GENRE_DIR.parent / "tree.toml"


class GenreError(ValueError):
    pass


class Genre(dict):
    """The merged genre data (a dict of sections) plus `.id` and `.log` (lines on what was merged)."""

    def __init__(self, gid, data, log):
        super().__init__(data)
        self.id = gid
        self.log = log

    def sec(self, name) -> dict:
        return self.get(name) or {}


def genre_path(gid: str, folder: Path = GENRE_DIR) -> Path:
    return folder / f"{gid}.toml"


def _read(gid, folder):
    p = genre_path(gid, folder)
    if not p.exists():
        return None
    return tomllib.loads(p.read_text(encoding="utf-8"))


def _tree_parent(gid):
    """Parent from tree.toml when the genre file has no [meta] parent (or no file)."""
    if not TREE_FILE.exists():
        return None
    tree = tomllib.loads(TREE_FILE.read_text(encoding="utf-8"))

    def walk(node):
        if isinstance(node, dict):
            if node.get("id") == gid and "parent" in node:
                return node["parent"]
            for v in node.values():
                r = walk(v)
                if r:
                    return r
        elif isinstance(node, list):
            for v in node:
                r = walk(v)
                if r:
                    return r
        return None
    return walk(tree)


def merge_parent(child: dict, parent: dict) -> tuple[dict, list]:
    """Sections the child shares with the parent: parent keys as the base, child keys win."""
    out, merged = copy.deepcopy(child), []
    for name, sec in child.items():
        if isinstance(sec, dict) and sec.get("shared_with_parent") is True and isinstance(parent.get(name), dict):
            base = copy.deepcopy(parent[name])
            base.update(sec)
            out[name] = base
            merged.append(name)
    return out, merged


def is_range(v) -> bool:
    return isinstance(v, dict) and "min" in v and "max" in v and all(
        isinstance(v[k], (int, float)) for k in ("min", "max"))


def is_weighted(v) -> bool:
    return isinstance(v, list) and v and all(isinstance(x, dict) and "weight" in x for x in v)


def blend_values(a, b, amount: float, path: str, log: list):
    """Blend b into a at `amount`. Only ranges and weighted lists blend; everything else stays a's."""
    if is_range(a) and is_range(b):
        out = dict(a)
        for k in ("min", "max", "common", "median"):
            if k in a and k in b and isinstance(a[k], (int, float)) and isinstance(b[k], (int, float)):
                out[k] = round(a[k] + (b[k] - a[k]) * amount, 3)
        log.append(f"blend {path}: {a.get('min')}-{a.get('max')} -> {out.get('min')}-{out.get('max')}")
        return out
    if is_weighted(a) and is_weighted(b):
        items = [dict(x, weight=x["weight"] * (1 - amount)) for x in a]
        items += [dict(x, weight=x["weight"] * amount, from_blend=True) for x in b]
        log.append(f"blend {path}: {len(a)} items at x{1 - amount:.2f} + {len(b)} items at x{amount:.2f}")
        return items
    if isinstance(a, dict) and isinstance(b, dict):
        return {k: (blend_values(v, b[k], amount, f"{path}.{k}", log) if k in b else v) for k, v in a.items()}
    return a


def load(gid: str, blend: dict | None = None, folder: Path = GENRE_DIR) -> Genre:
    log = []
    data = _read(gid, folder)
    if data is None:
        known = sorted(p.stem for p in folder.glob("*.toml"))
        raise GenreError(f"no genre file {genre_path(gid, folder)}; known genres: {', '.join(known)}")
    log.append(f"genre {gid}: {genre_path(gid, folder).name}")
    seen = {gid}
    parent_id = (data.get("meta") or {}).get("parent") or _tree_parent(gid)
    while parent_id:
        if parent_id in seen:
            log.append(f"parent {parent_id}: loop in the parent chain, stopped")
            break
        seen.add(parent_id)
        pdata = _read(parent_id, folder)
        if pdata is None:
            log.append(f"parent {parent_id}: no genre file yet, nothing merged")
            break
        data, merged = merge_parent(data, pdata)
        log.append(f"parent {parent_id}: merged {', '.join(merged) if merged else 'nothing (no section shared)'}")
        parent_id = (pdata.get("meta") or {}).get("parent") or _tree_parent(parent_id)
    if blend:
        other_id, amount = blend["with"], float(blend["amount"])
        other = _read(other_id, folder)
        if other is None:
            log.append(f"blend {other_id}: no genre file yet, blend skipped")
        elif amount > 0:
            blog = []
            for name, sec in list(data.items()):
                if name in ("meta", "sources", "references", "measured") or name not in other:
                    continue
                data[name] = blend_values(sec, other[name], amount, name, blog)
            log.append(f"blend {other_id} at {amount:.2f}: {len(blog)} values blended")
            log += ["  " + x for x in blog]
    return Genre(gid, data, log)
