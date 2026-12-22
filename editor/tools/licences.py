"""Write docs/licences.md: every third-party part the installer ships, with its licence.

Run from the repository: python editor/tools/licences.py
After a change to the recorded instruments only (`instruments_src/`):
python editor/tools/licences.py --instruments rewrites just their section in both files.
Reads `cargo tree` (normal dependencies of the app and the plugin host, Windows target), the
npm packages the page bundles (package.json dependencies and what they pull in), and the
vendored C++ headers. Flags every licence that isn't MIT, Apache 2.0, BSD, zlib, ISC, MPL 2.0,
Unicode, Unlicense, CC0, 0BSD or BSL-1.0 (Boost).
"""

import json
import os
import re
import subprocess
import sys
import tomllib

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
EDITOR = os.path.join(ROOT, "editor")
OK = {"MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "Zlib", "ISC", "MPL-2.0", "Unicode-3.0",
      "Unicode-DFS-2016", "Unlicense", "CC0-1.0", "0BSD", "BSL-1.0", "Apache-2.0 WITH LLVM-exception",
      "MIT-0"}


C_LIBS = [
    ("libgit2-sys", "1.9", "GPL-2.0 WITH GCC-exception-2.0",
     "libgit2: the linking exception allows linking it into any program; its COPYING file ships in docs/licences.txt"),
    ("libz-sys", "", "Zlib", "zlib: bundled by libz-sys for libgit2"),
    ("aotuv_lancer_vorbis_sys", "", "BSD-3-Clause", "libvorbis (aoTuV): the Ogg Vorbis encoder behind vorbis_rs"),
    ("ogg_next_sys", "", "BSD-3-Clause", "libogg: the Ogg container behind vorbis_rs"),
]


def acceptable(expr: str) -> bool:
    """An SPDX expression is fine when one OR choice has only acceptable parts."""
    expr = expr.replace("/", " OR ").strip()
    if not expr:
        return False
    for choice in re.split(r"\s+OR\s+", expr.strip("()")):
        parts = [p.strip("() ") for p in re.split(r"\s+AND\s+", choice)]
        if all(p in OK for p in parts):
            return True
    return False


CRATE_DIRS = {}
CRATE_INFO = {}
LICENCE_FILE = re.compile(r"^(licen[cs]e|copying|unlicense|notice)([-_.].*)?$", re.I)


def read_text(path):
    with open(path, encoding="utf-8", errors="replace") as h:
        return h.read().replace("\r\n", "\n").strip()


def licence_texts(folder):
    """The licence files in a package folder, as (file name, text)."""
    out = []
    if folder and os.path.isdir(folder):
        for f in sorted(os.listdir(folder)):
            full = os.path.join(folder, f)
            if os.path.isfile(full) and LICENCE_FILE.match(f) and not f.lower().endswith((".spdx", ".py", ".rs")):
                out.append((f, read_text(full)))
    return out


def registry_dir(name):
    """The folder of a package in the cargo registry, by crate name (any version)."""
    for (n, _), d in CRATE_DIRS.items():
        if n == name:
            return d
    return None


def write_texts(cr, nm):
    """docs/licences.txt: the licence text of every part the installer ships. The installer
    bundles it and Help > Licences shows it. Identical texts are printed once."""
    groups = {}
    order = []
    missing = []

    def add(part, texts):
        if not texts:
            missing.append(part)
        for _, t in texts:
            if t not in groups:
                groups[t] = []
                order.append(t)
            if part not in groups[t]:
                groups[t].append(part)

    # C libraries first: their text is required and is not in the Rust crate's own files
    extra = []
    for label, path, note in [
        ("libgit2 1.9 (C library, linked into music-editor)",
         os.path.join(registry_dir("libgit2-sys") or "", "libgit2", "COPYING"),
         "libgit2 is GPL 2.0 with the GCC linking exception, which allows linking it into any program.\n"
         "Its COPYING file below also holds the notices of the libraries libgit2 bundles."),
        ("zlib (C library, linked into music-editor by libz-sys)",
         os.path.join(registry_dir("libz-sys") or "", "src", "zlib", "LICENSE"), "zlib licence."),
    ]:
        extra.append((label, note, read_text(path)))
    for label, folder in [("Signalsmith Stretch (vendored C++)", "signalsmith-stretch"),
                          ("Signalsmith Linear (vendored C++)", "signalsmith-linear")]:
        add(label, licence_texts(os.path.join(EDITOR, "engine", "vendor", "signalsmith", folder)))
    for (n, v), _ in cr:
        add(f"{n} {v}", licence_texts(CRATE_DIRS.get((n, v))))
    for n, (v, _) in nm:
        add(f"{n} {v} (npm)", licence_texts(os.path.join(EDITOR, "node_modules", *n.split("/"))))

    lic_of = dict(cr)
    bar = "=" * 78
    lines = ["otodaw: licences", "",
             "otodaw is free software under the GNU Affero General Public License, version 3. Its text is in",
             "the LICENSE file, and the source is at https://github.com/joffewilliam/otodaw.", "",
             "otodaw includes the parts below. Each licence text is printed once, followed by",
             "the parts it covers.", ""]
    for label, note, text in extra:
        lines += [bar, label, note, bar, "", text, ""]
    for t in order:
        lines += [bar, "Used by:"] + ["  " + p for p in groups[t]] + [bar, "", t, ""]
    if missing:
        lines += [bar, "Parts whose package has no licence file. They are used under the licence named",
                  "here; the text of the Apache 2.0, MIT and BSD licences is printed above.", bar, ""]
        for p in missing:
            name, ver = p.split(" ")[:2]
            authors, repo = CRATE_INFO.get((name, ver), ("", ""))
            lines += [f"  {p}: {lic_of.get((name, ver), '')}", f"    authors: {authors or 'not given'}",
                      f"    source: {repo or 'not given'}"]
        lines += [""]
    lines += instruments_txt()
    out = os.path.join(ROOT, "docs", "licences.txt")
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))
    print(f"{out}: {os.path.getsize(out)} bytes, {len(order)} distinct texts, {len(missing)} parts without a licence file")


INSTRUMENTS_MD = "## Recorded instruments"
INSTRUMENTS_TXT = "Recorded instruments that come with the app"
BAR = "=" * 78


def recorded_instruments():
    """The instruments the installer ships, from their recipes: (name, sources, licence, credit)."""
    out = []
    folder = os.path.join(ROOT, "instruments_src")
    for f in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
        if not f.endswith(".toml"):
            continue
        with open(os.path.join(folder, f), "rb") as h:
            r = tomllib.load(h)
        srcs = {r.get("source")} | {p.get("source") for p in r.get("parts", []) + r.get("keys", [])}
        out.append((r["name"], sorted(s.split("/")[-1] for s in srcs if s), r["licence"], r["credit"]))
    return sorted(out)


def instrument_notices():
    """The notices a source's licence asks to be passed on (instruments_src/notices/*.txt)."""
    folder = os.path.join(ROOT, "instruments_src", "notices")
    return [(f[:-4], read_text(os.path.join(folder, f)))
            for f in sorted(os.listdir(folder)) if f.endswith(".txt")] if os.path.isdir(folder) else []


def instruments_md():
    inst = recorded_instruments()
    bad = [n for n, _, lic, _ in inst if lic not in ("CC0-1.0", "Unlicense", "CC-BY-4.0", "MIT")]
    lines = [INSTRUMENTS_MD, "",
             f"The {len(inst)} instruments in `instruments/` are shipped. `tools/music/build_instruments.py` builds",
             "them from the recipes in `instruments_src/`, only from recordings that may be redistributed and",
             "sold: CC0, the Unlicense, CC BY 4.0 and MIT. `docs/licences.txt` lists each one's credit and prints the notices",
             "that CC BY 4.0 and MIT ask for (`instruments_src/notices/`).",
             "",
             "| Instrument | Source | Licence | Credit |", "|---|---|---|---|"]
    lines += [f"| {n} | {', '.join(s)} | {lic}{' **check**' if n in bad else ''} | {c.replace('|', '/')} |" for n, s, lic, c in inst]
    return lines + [""]


def instruments_txt():
    inst = recorded_instruments()
    lines = [BAR, INSTRUMENTS_TXT, BAR, "",
             "Each instrument is built from the recordings named here. CC0-1.0 and Unlicense recordings are",
             "in the public domain. The notices of the CC-BY-4.0 and MIT recordings follow the list.", ""]
    for n, s, lic, c in inst:
        lines += [f"  {n}: {lic}", f"    {c}"]
    lines += [""]
    for name, text in instrument_notices():
        used = [n for n, s, _, _ in inst if name in s]
        lines += [BAR, "Used by:"] + ["  " + n + " (instrument)" for n in used] + [BAR, "", text, ""]
    return lines


def instruments_only():
    """Rewrite the recorded instruments' section of both files, nothing else."""
    md = os.path.join(ROOT, "docs", "licences.md")
    with open(md, encoding="utf-8") as f:
        text = f.read()
    if INSTRUMENTS_MD in text:
        a = text.index(INSTRUMENTS_MD)
        b = text.index("\n## ", a + 1) + 1
    else:
        a = b = text.index("## Plugin host and vendored code")
    with open(md, "w", encoding="utf-8", newline="\n") as f:
        f.write(text[:a] + "\n".join(instruments_md()) + "\n" + text[b:])
    txt = os.path.join(ROOT, "docs", "licences.txt")
    with open(txt, encoding="utf-8") as f:
        text = f.read()
    head = BAR + "\n" + INSTRUMENTS_TXT
    a = text.index(head) if head in text else len(text.rstrip("\n")) + 1
    with open(txt, "w", encoding="utf-8", newline="\n") as f:
        f.write(text[:a].rstrip("\n") + "\n" + "\n".join(instruments_txt()))
    print(f"{md} and {txt}: {len(recorded_instruments())} recorded instruments")


def crates():
    out = subprocess.run(
        ["cargo", "tree", "-p", "music-editor", "-p", "music-plughost", "-e", "normal,no-proc-macro",
         "--target", "x86_64-pc-windows-msvc", "--prefix", "none", "-f", "{p}\t{l}"],
        cwd=EDITOR, capture_output=True, text=True, encoding="utf-8", check=True).stdout
    meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--offline"],
                                     cwd=EDITOR, capture_output=True, text=True, encoding="utf-8", check=True).stdout)
    local = {p["name"] for p in meta["packages"] if p["source"] is None}
    global CRATE_DIRS
    CRATE_DIRS = {(p["name"], p["version"]): os.path.dirname(p["manifest_path"]) for p in meta["packages"]}
    for p in meta["packages"]:
        CRATE_INFO[(p["name"], p["version"])] = (", ".join(p.get("authors") or []), p.get("repository") or "")
    seen = {}
    for line in out.splitlines():
        if "\t" not in line:
            continue
        p, lic = line.split("\t", 1)
        p = p.replace(" (*)", "").replace(" (proc-macro)", "").strip()
        bits = p.split(" ")
        name, ver = bits[0], bits[1].lstrip("v") if len(bits) > 1 else ""
        if name in local:
            continue
        seen[(name, ver)] = lic.replace(" (*)", "").strip()
    return sorted(seen.items())


def npm():
    pkg = json.load(open(os.path.join(EDITOR, "package.json"), encoding="utf-8"))
    todo = list(pkg.get("dependencies", {}))
    seen = {}
    while todo:
        n = todo.pop()
        if n in seen:
            continue
        f = os.path.join(EDITOR, "node_modules", *n.split("/"), "package.json")
        if not os.path.isfile(f):
            seen[n] = ("?", "not installed")
            continue
        j = json.load(open(f, encoding="utf-8"))
        lic = j.get("license") or ""
        if isinstance(lic, dict):
            lic = lic.get("type", "")
        seen[n] = (j.get("version", "?"), lic)
        todo.extend(j.get("dependencies", {}))
    return sorted(seen.items())


def row(name, ver, lic):
    flag = "" if acceptable(lic) else " **check**"
    return f"| {name} | {ver} | {lic or 'none given'}{flag} |"


def main():
    if "--instruments" in sys.argv:
        return instruments_only()
    cr = crates()
    nm = npm()
    flagged = [(n, v, l) for (n, v), l in cr if not acceptable(l)] + [(n, v, l) for n, (v, l) in nm if not acceptable(l)]
    lines = [
        "# Licences",
        "",
        "Every third-party part the Windows installer ships, from `python editor/tools/licences.py`.",
        "Run it again after a dependency change; it also writes `docs/licences.txt`, the full texts",
        "that the installer bundles and Help > Licences shows. A licence that isn't MIT, Apache 2.0, BSD, zlib, ISC,",
        "MPL 2.0, Unicode, Unlicense, CC0, 0BSD or Boost is marked **check**.",
        "",
        "## Licences to know about",
        "",
    ]
    # C libraries that -sys crates compile into the app: the crate's own licence is not theirs
    clibs = [(n, v, l, why) for n, v, l, why in C_LIBS if any(c == n for (c, _), _ in cr)]
    lines += ["| Part | Version | Licence |", "|---|---|---|"]
    lines += [row(n, v, l) for n, v, l in flagged]
    lines += [f"| {why.split(':')[0]} (C library in `{n}`) | {v} | {l} **check**: {why.split(': ', 1)[1]} |" for n, v, l, why in clibs if not acceptable(l)]
    lines += [
        "",
        "C libraries compiled in by `-sys` crates (the crate licence above covers only the Rust side):",
        "",
        "| Crate | C library | Licence |",
        "|---|---|---|",
    ] + [f"| {n} | {why.split(':')[0]} | {l} |" for n, v, l, why in clibs]
    lines += [
        "",
        "Outside the code:",
        "",
        "- **Surge XT** (GPL 3) and **sfizz** (BSD 2-Clause) are not shipped, and no part of the app",
        "  needs them: its own synth and instruments make every sound. A user who has them can load",
        "  them as plugins like any other. Shipping Surge XT would bring GPL 3 terms.",
        "- **Sample libraries** are not shipped. Several forbid redistribution; their terms are in",
        "  `tools/music/CREDITS.md` and `tools/music/assets.lock.json` (both shipped, for the",
        "  browser's licence column). The recorded instruments below are shipped: they are built only",
        "  from libraries that allow it.",
        "- **WebView2** is Microsoft's runtime, already part of Windows 11; the installer downloads",
        "  its bootstrapper only when it's missing.",
        "- The **Visual C++ runtime** is linked into both exes (`editor/.cargo/config.toml`,",
        "  `+crt-static`), so a clean PC needs no redistributable.",
        "",
    ] + instruments_md() + [
        "## Plugin host and vendored code",
        "",
        "| Part | Where | Licence |",
        "|---|---|---|",
        "| music-plughost.exe | `editor/plughost` (this project) | ours |",
        "| Signalsmith Stretch | `editor/engine/vendor/signalsmith/signalsmith-stretch` | MIT |",
        "| Signalsmith Linear | `editor/engine/vendor/signalsmith/signalsmith-linear` | MIT |",
        "",
        f"## npm packages bundled into the page ({len(nm)})",
        "",
        "| Package | Version | Licence |",
        "|---|---|---|",
    ] + [row(n, v, l) for n, (v, l) in nm] + [
        "",
        f"## Rust crates ({len(cr)})",
        "",
        "Normal dependencies of `music-editor` and `music-plughost` for `x86_64-pc-windows-msvc`;",
        "build tools and dev dependencies aren't shipped and aren't listed.",
        "",
        "| Crate | Version | Licence |",
        "|---|---|---|",
    ] + [row(n, v, l) for (n, v), l in cr] + [""]
    out = os.path.join(ROOT, "docs", "licences.md")
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines))
    print(f"{out}: {len(cr)} crates, {len(nm)} npm packages, {len(flagged) + sum(1 for c in C_LIBS if not acceptable(c[2]))} to check")
    for n, v, l in flagged:
        print(f"  check: {n} {v} {l}")
    write_texts(cr, nm)


if __name__ == "__main__":
    sys.exit(main())
