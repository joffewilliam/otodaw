"""What the Rust model has that daw.py does not, and how parity.py compares around it.

The Rust model (editor/model, run as daw-rs) is the reference. New commands are added there only;
the Python command code (daw/commands.py) is frozen and will retire. So the two sides differ in a
known, short list of places. This file is that list. parity.py applies it to the daw-rs output
(and, for commands.log, to the daw-rs file text) before the line-for-line compare. Every other
line still has to match exactly.

Each RULE names the command it covers and does one thing to the Rust side:
  - drop lines that belong to a Rust-only command or subcommand (matched as whole lines, exact text), or
  - turn a Rust line into the Python line it extends (only the named, Rust-only part is changed;
    the rest of the line must be there unchanged, or the line is left alone and shows as a difference).

Lines a rule changes or drops are counted. parity.py prints the count of every rule at the end.
When Rust-only text changes (a new example line, a new subcommand), the compare fails until the
list below says so: that is on purpose. Edit the lists, nothing else.

Rust-only commands are not compared with Python at all. They run in parity/rust_only/*.txt
(see rust_only.py).
"""
from __future__ import annotations

import re
from collections import Counter
from dataclasses import dataclass


@dataclass(frozen=True)
class Rule:
    id: str
    command: str
    what: str


RULES = [
    Rule("help-list-roll", "roll",
         "The overview `help` lists `roll`, a command daw.py does not have: its one usage line is dropped."),
    Rule("help-pattern-text", "pattern",
         "`help pattern`: the description starts with text about named patterns and the one-shot part is "
         "reworded; the text from `Steps:` on must equal Python's, and the line becomes Python's."),
    Rule("help-pattern-usage", "pattern",
         "`help pattern`: the usage lines of the named-pattern subcommands (new, clone, rename, set, row, "
         "place, unplace, remove, list) are dropped."),
    Rule("help-pattern-examples", "pattern",
         "`help pattern`: the example lines for named patterns are dropped."),
    Rule("help-fx-text", "fx",
         "`help fx`: the description has one extra passage on bypass, enable and move after `in chain "
         "order.`; it is cut and the rest must equal Python's."),
    Rule("help-fx-usage", "fx",
         "`help fx`: the usage lines for bypass, enable and move are dropped."),
    Rule("help-fx-examples", "fx",
         "`help fx`: the example lines for bypass and move are dropped."),
    Rule("error-fx-subcommands", "fx",
         "A bad `fx <track> <sub>` lists the subcommands. Python's list plus Rust's `bypass, enable, "
         "move` is accepted, nothing else."),
    Rule("error-usage-help-suffix", "pattern",
         "An error's usage line gets `  (help <command>)` when a command has more than one usage. "
         "Rust has several for `pattern`, Python one: the suffix is cut from that one line (fx has "
         "several in both, so no rule)."),
]
RULE_IDS = [r.id for r in RULES]

# ---------------------------------------------------------------- the lists (Rust-only text)
OVERVIEW_ROLL = "  roll <track> <bar[:beat]> [clip=<index>]"

PATTERN_USAGES = {
    "  pattern new <name> [bars=1] [step=1/16] [swing=50] [from=<pattern>]",
    "  pattern clone <name> <new name>",
    "  pattern rename <old> <new>",
    "  pattern set <name> [bars=] [step=] [swing=]",
    "  pattern row <name> <track> [\"<steps>\"] [sample=<sample>] [remove]",
    "  pattern place <name> <bar> [times=1]",
    "  pattern unplace <name> <bar>",
    "  pattern remove <name> [clips]",
    "  pattern [list]",
}
PATTERN_EXAMPLES = {
    "  pattern new beat bars=1 swing=58",
    "  pattern row beat kick sample=kick \"x - - - x - - - x - - - x - - -\"",
    "  pattern row beat hat \"x@60 - x@90 - x@60 - x@90 - x@60 - x@90 - x@60 - x@90 -\"",
    "  pattern place beat 1 times=8",
    "  pattern set beat swing=62",
}
# Python's description is "pattern: <PY_PATTERN_HEAD><tail>"; Rust's is "pattern: Named patterns ...
# <RS_PATTERN_MARK><tail>" with the same tail.
PY_PATTERN_HEAD = "Place a repeated pattern over bars from one line. "
RS_PATTERN_START = "Named patterns "
RS_PATTERN_MARK = "One-shot placement of a line over bars: pattern <track> <bars> <sample> \"<steps>\". "

FX_USAGES = {
    "  fx <track> bypass <n|effect>",
    "  fx <track> enable <n|effect>",
    "  fx <track> move <n|effect> to <n>",
}
FX_EXAMPLES = {
    "  fx bass_a bypass 2",
    "  fx bass_a move ott to 1",
}
# Rust's description is "fx: Effects on a track, in chain order. <FX_EXTRA>Effects: ..."
FX_HEAD = "fx: Effects on a track, in chain order. "
FX_EXTRA_START = "bypass keeps an effect in the chain"
FX_TAIL_START = "Effects: "

FX_SUBS_PY = "use add, set, remove or clear"
FX_SUBS_RS = "use add, set, remove, bypass, enable, move or clear"
PATTERN_ONE_USAGE = "  usage: pattern <track> <bars> <sample> \"<steps>\" [loop] [gain=] [step=1/8] [add]"
HELP_SUFFIX = "  (help pattern)"


# ---------------------------------------------------------------- applying
COUNTS: Counter = Counter()


def reset():
    COUNTS.clear()


def _skip(rule: str, n: int = 1):
    COUNTS[rule] += n


_PREFIX = re.compile(r"^(\d+): (.*)$")


def fix_output(lines: list[str]) -> list[str]:
    """The daw-rs output lines as Python would print them, as far as the rules go. Output lines of a
    command carry `<n>: `; the lines of a help block share one n."""
    out: list[str] = []
    section: tuple[str, str] | None = None            # (n, "overview" | command) of the help block we are in
    for i, line in enumerate(lines):
        m = _PREFIX.match(line)
        if m:
            n, text = m.group(1), m.group(2)
            if section and section[0] != n:
                section = None
            if text.startswith("daw.py <song> <command>"):
                section = (n, "overview")
            else:
                h = re.match(r"^(\w+): ", text)
                nxt = _PREFIX.match(lines[i + 1]) if i + 1 < len(lines) else None
                if h and nxt and nxt.group(1) == n and nxt.group(2).startswith(f"  {h.group(1)} "):
                    section = (n, h.group(1))
            kind = section[1] if section and section[0] == n else None
            new = _fix_help_line(kind, text)
            if new is None:
                continue                                # dropped
            out.append(f"{n}: {new}" if new != text else line)
            continue
        out.append(_fix_plain(line))
    return out


def _fix_help_line(kind: str | None, text: str) -> str | None:
    """-> the line to compare, or None to drop it."""
    if kind == "overview" and text == OVERVIEW_ROLL:
        _skip("help-list-roll")
        return None
    if kind == "pattern":
        if text.startswith("pattern: " + RS_PATTERN_START) and RS_PATTERN_MARK in text:
            tail = text.split(RS_PATTERN_MARK, 1)[1]
            _skip("help-pattern-text")
            return "pattern: " + PY_PATTERN_HEAD + tail
        if text in PATTERN_USAGES:
            _skip("help-pattern-usage")
            return None
        if text in PATTERN_EXAMPLES:
            _skip("help-pattern-examples")
            return None
    if kind == "fx":
        if text.startswith(FX_HEAD + FX_EXTRA_START) and FX_TAIL_START in text:
            tail = text.split(FX_TAIL_START, 1)[1]
            _skip("help-fx-text")
            return FX_HEAD + FX_TAIL_START + tail
        if text in FX_USAGES:
            _skip("help-fx-usage")
            return None
        if text in FX_EXAMPLES:
            _skip("help-fx-examples")
            return None
    return _fix_plain(text)


def _fix_plain(line: str) -> str:
    """Rules for lines that can stand anywhere: errors and their usage lines (also commands.log)."""
    if FX_SUBS_RS in line and "error: fx " in line and line.count(FX_SUBS_RS) == 1:
        _skip("error-fx-subcommands")
        return line.replace(FX_SUBS_RS, FX_SUBS_PY)
    if line == PATTERN_ONE_USAGE + HELP_SUFFIX:
        _skip("error-usage-help-suffix")
        return PATTERN_ONE_USAGE
    return line


def fix_file_text(text: str) -> str:
    """The text of a song-side file (commands.log) from daw-rs, as Python would write it."""
    return "\n".join(_fix_plain(x) for x in text.split("\n"))


def summary() -> list[str]:
    rows = ["Rust-only additions skipped (lines):"]
    for r in RULES:
        rows.append(f"  {r.id:<26} {r.command:<8} {COUNTS[r.id]}")
    return rows
