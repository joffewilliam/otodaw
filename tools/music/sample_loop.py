"""Find a loop in the recording of a held note, so the note plays for as long as it is held.

build_instruments.py uses it for every recording of a sustained instrument whose source has no
loop of its own (docs/instrument_files.md, "Loops").

    steady(x, sr)                 the steady part of a recording and how fast its level moves
    find_loop(x, sr, hz, ...)     a loop in it: the audio to write and the loop, or why there is none

The loop is written into the audio: the last frames of the loop are a crossfade from the
recording's end of the loop to the frames before the loop's start, so the frame after the loop's
last one is the loop's first, as recorded. The player needs no crossfade of its own for it.
"""
import numpy as np
from scipy import signal

# A recording decays when the level of its steady part falls faster than this.
DECAY_DB_S = -2.0
# The steady part runs from the first to the last stretch of STEADY_RUN_S seconds that stays
# within this many dB of the note's middle level.
STEADY_DB = 3.0
STEADY_RUN_S = 0.25
# The shortest steady part a loop is looked for in.
MIN_STEADY_S = 0.6
# The shortest loop.
MIN_LOOP_S = 0.35
# The longest crossfade, and the shortest between two sides that are not in step (30 ms when
# they are).
MAX_FADE_S = 1.0
MIN_FADE_S = 0.1
# The two ends of a loop are compared over this long before and after each.
MATCH_S = 0.1
# The level at the loop's two ends differs by at most this; when no two places do, by the second.
ENDS_DB = (1.0, 2.0)
# How much a longer loop counts against a better match of its ends: the whole steady part is
# worth this much correlation.
LENGTH_WORTH = 0.5
# Frames kept after the loop's end: the loop's first frames again.
AFTER = 64

# What a held note made from the loop must pass, at every time round:
# the level of every stretch around the join stays within this of the levels the loop has away
# from the join (its 2nd to 98th percentile),
BUMP_DB = 1.5
# the level just after the join is within this of the level just before the crossfade,
STEP_DB = 2.0
# no jump from one frame to the next at the join is larger than this times the largest in the
# loop away from the join,
CLICK = 1.5
# and the pitch just after the join is within this many cents of the pitch just before the
# crossfade, or within what the recording itself moves between neighbouring stretches (the
# 90th percentile, 5 cents added), at most PITCH_MOST.
PITCH_CENTS = 15.0
PITCH_MOST = 35.0


def level_curve(x, sr, hop_s=0.01, smooth_s=0.4):
    """The level in dB every `hop_s` seconds, a mean over `smooth_s`, and the hop in frames."""
    p = np.mean(x ** 2, axis=1) if x.ndim == 2 else x ** 2
    h = max(1, int(hop_s * sr))
    n = len(p) // h
    if n == 0:
        return np.array([-120.0]), h
    e = p[:n * h].reshape(n, h).mean(axis=1)
    k = max(1, int(round(smooth_s / hop_s)))
    if n >= k:
        c = np.concatenate([[0.0], np.cumsum(e)])
        lo = np.clip(np.arange(n) - k // 2, 0, n)
        hi = np.clip(np.arange(n) - k // 2 + k, 0, n)
        e = (c[hi] - c[lo]) / np.maximum(hi - lo, 1)
    return 10 * np.log10(np.maximum(e, 1e-12)), h


def steady(x, sr):
    """The steady part of a note: {"a", "b"} (frames: it starts after the attack and ends before
    the release), "seconds" and "slope" (dB a second its level moves). None for a recording too
    short to have one. A struck or plucked note has one too: a short one with a steep slope."""
    e, h = level_curve(x, sr)
    if len(e) < 20:
        return None
    on = np.flatnonzero(e > float(np.max(e)) - 20.0)
    i0, i1 = int(on[0]), int(on[-1]) + 1
    if i1 - i0 < 10:
        return None
    mid = float(np.median(e[i0:i1]))
    ok = np.abs(e[i0:i1] - mid) <= STEADY_DB
    # the runs inside the band that last: the attack passes through it faster
    need = max(2, int(STEADY_RUN_S * sr / h))
    runs, start = [], None
    for i, v in enumerate(np.append(ok, False)):
        if v and start is None:
            start = i
        elif not v and start is not None:
            if i - start >= need:
                runs.append((start, i))
            start = None
    if not runs:
        return None
    r0, r1 = runs[0][0] + i0, runs[-1][1] + i0
    t = np.arange(r1 - r0) * h / sr
    slope = float(np.polyfit(t, e[r0:r1], 1)[0]) if r1 - r0 >= 8 else -99.0
    # the smoothing blurs the ends by half its length
    edge = int(0.2 * sr)
    a, b = r0 * h + edge, r1 * h - edge
    return {"a": a, "b": max(a, b), "seconds": max(0, b - a) / sr, "slope": slope, "level": mid}


def _corr(u, v):
    d = float(np.sqrt(np.dot(u, u) * np.dot(v, v)))
    return float(np.dot(u, v)) / d if d > 1e-20 else 0.0


def _db(p):
    return 10 * np.log10(max(float(p), 1e-20))


def _levels(x, sr, win):
    """Level in dB of windows of `win` frames, half a window apart."""
    p = np.mean(x ** 2, axis=1) if x.ndim == 2 else x ** 2
    c = np.concatenate([[0.0], np.cumsum(p)])
    at = np.arange(0, len(p) - win + 1, max(1, win // 2))
    return 10 * np.log10(np.maximum((c[at + win] - c[at]) / win, 1e-20))


def candidates(m, sr, a, b, ends_db=ENDS_DB[0]):
    """Loops (score, start, end, match) in the steady part a..b of the mono recording `m`, best
    first. The start is one of a few places early in the steady part, a crossfade's length after
    its start. The end is where the audio around it is most like the audio around the start
    (normalised cross-correlation over MATCH_S before and after), with the level within
    `ends_db`. A later end counts for more (LENGTH_WORTH), and no loop is shorter than half of
    what is left of the steady part after its start."""
    w = int(MATCH_S * sr)
    b = min(b, len(m) - w - AFTER - 1)
    span = b - a
    cap = int(min(MAX_FADE_S * sr, span / 4))
    s_lo = a + max(cap, w)
    room = b - s_lo
    least = int(MIN_LOOP_S * sr)
    if room < least + w:
        return [], cap
    found = []
    starts = sorted({s_lo + int(room * f) for f in (0.0, 0.03, 0.06, 0.1, 0.14, 0.19, 0.25, 0.32, 0.4, 0.5)})
    for s in starts:
        first = s + max(least, int(0.5 * (b - s)))
        if first >= b:
            continue
        t = m[s - w:s + w]
        seg = m[first - w:b + w]
        tt = float(np.dot(t, t))
        if tt < 1e-16 or len(seg) < len(t):
            continue
        c = signal.correlate(seg, t, mode="valid", method="fft")
        cs = np.concatenate([[0.0], np.cumsum(seg ** 2)])
        en = np.maximum(cs[2 * w:] - cs[:len(cs) - 2 * w], 1e-20)
        ncc = c / np.sqrt(en * tt)
        off = np.abs(10 * np.log10(en / tt))
        score = ncc + LENGTH_WORTH * (first - s + np.arange(len(ncc))) / max(1, room)
        score[off > ends_db] = -9.0
        # the best few ends of this start, at least 20 ms apart
        gap = int(0.02 * sr)
        sc = score.copy()
        for _ in range(4):
            k = int(np.argmax(sc))
            if sc[k] <= -8.0:
                break
            found.append((float(sc[k]), s, first + k, float(ncc[k])))
            sc[max(0, k - gap):k + gap + 1] = -9.0
    found.sort(key=lambda f: -f[0])
    return found, cap


def fade_frames(m, sr, s, e, cap, match):
    """How long the crossfade of the loop s..e is, and whether the two sides stay in step over
    it. Two sides in step (a solo note: correlation 0.85 or more) get the longest crossfade
    that keeps them in step. Sides that are never in step get the longest there is room for
    (many players, noise), or half a second when the ends matched well (one voice whose pitch
    moves: the longer two takes of it sound together, the more it sounds like two players)."""
    cap = int(min(cap, (e - s) // 2))
    x = cap
    while x >= int(0.08 * sr):
        if _corr(m[s - x:s], m[e - x:e]) >= 0.85:
            return x, True
        x //= 2
    if match >= 0.8:
        return max(int(0.03 * sr), min(cap, int(0.5 * sr))), False
    return max(int(0.03 * sr), cap), False


def bake(x, s, e, n):
    """The audio with the loop s..e made seamless: its last `n` frames fade from the recording to
    the `n` frames before the start, at one level (the weights follow how alike the two sides
    are), and the loop's first frames follow its end."""
    m = x.mean(axis=1)
    r = min(1.0, max(0.0, _corr(m[e - n:e], m[s - n:s])))
    t = ((np.arange(n) + 0.5) / n)[:, None]
    out, into = 1.0 - t, t
    norm = np.sqrt(out ** 2 + into ** 2 + 2 * out * into * r)
    y = x[:e + AFTER].copy()
    y[e - n:e] = (x[e - n:e] * out + x[s - n:s] * into) / norm
    y[e:e + AFTER] = x[s:s + AFTER]
    return y


# The held note: HELD_S seconds of the recording with its loop going round, as the test of the
# built instruments plays it (recorded_instruments.rs, which allows 2 dB and 6 dB).
HELD_S = 20.0
# Every 100 ms stretch within 0.3 s of a join has a level at most this many dB outside the
# levels of the note away from the joins (their 2nd to 98th percentile).
HELD_BUMP_DB = 1.0
# The level from 18 to 19 s is within this many dB of the level from 2 to 3 s.
HELD_DB = 4.0


def held(m, sr, s, e):
    """The held note of the mono recording `m` with the loop s..e: (the most a level near a
    join is outside the levels away from the joins in dB, the level at 18-19 s less the level
    at 2-3 s in dB)."""
    total = int(HELD_S * sr)
    idx = np.arange(total)
    over = idx >= e
    idx[over] = s + (idx[over] - e) % (e - s)
    # the mean square of every 50 ms; a 100 ms stretch is two of them
    hop = int(0.05 * sr)
    sq = (m[idx] ** 2)[: total // hop * hop].reshape(-1, hop).mean(axis=1)
    lv = 10 * np.log10(np.maximum((sq[:-1] + sq[1:]) / 2, 1e-20))
    at = np.arange(len(lv)) * hop
    keep = (at >= sr) & (at < int((HELD_S - 0.5) * sr) - 2 * hop)
    joins = np.arange(e, int((HELD_S - 0.5) * sr), e - s)
    w, near = 2 * hop, int(0.3 * sr)
    close = np.zeros(len(lv), dtype=bool)
    for j in joins:
        close |= (at + w + near > j) & (at < j + near)
    away = np.sort(lv[keep & ~close])
    if len(away) < 20:
        away = np.sort(lv[keep])
    lo, hi = away[len(away) * 2 // 100], away[min(len(away) * 98 // 100, len(away) - 1)]
    by = lv[keep & close]
    bump = float(max(np.max(by - hi), np.max(lo - by), 0.0)) if len(by) else 0.0
    early, late = sq[int(2.0 * sr) // hop:int(3.0 * sr) // hop].mean(), sq[int(18.0 * sr) // hop:int(19.0 * sr) // hop].mean()
    return bump, float(10 * np.log10(max(late, 1e-20)) - 10 * np.log10(max(early, 1e-20)))


def check(y, sr, s, e, n, hz, yin):
    """Play the loop round and measure the join. Returns (problem or None, what was measured)."""
    m = y.mean(axis=1)
    period = sr / hz if hz else 0.0
    win = int(max(0.05 * sr, 4 * period))
    got = {}
    # level: the stretches from before the crossfade to after the join, against the loop's own
    body = y[s:e - n]
    if len(body) < 4 * win:
        body = y[s:e]
    lv = _levels(body, sr, win)
    lo, hi = (np.percentile(lv, 2), np.percentile(lv, 98)) if len(lv) >= 8 else (float(np.min(lv)), float(np.max(lv)))
    pre, post = int(0.1 * sr) + win, int(0.15 * sr) + win
    a = max(0, e - n - pre)
    join = np.concatenate([y[a:e], y[s:min(e, s + post)]])
    jl = _levels(join, sr, win)
    bump = max(float(np.max(jl)) - hi, lo - float(np.min(jl)), 0.0)
    got["bump_db"] = round(bump, 2)
    q = int(0.25 * sr)
    before = y[max(0, e - n - q):e - n]
    after = y[s:min(e, s + q)]
    step = _db(np.mean(after ** 2)) - _db(np.mean(before ** 2))
    got["step_db"] = round(step, 2)
    # click: the largest jump between two frames at the join and where the crossfade starts
    d = np.abs(np.diff(np.concatenate([m[a:e], m[s:min(e, s + post)]])))
    at_join, at_fade, near = e - a - 1, e - n - a - 1, int(0.002 * sr)
    jump = max(float(np.max(d[max(0, at_join - near):at_join + near + 1])), float(np.max(d[max(0, at_fade - near):at_fade + near + 1])))
    ref = float(np.max(np.abs(np.diff(m[s:e - n])))) if e - n - s > 2 else 0.0
    got["jump"] = round(jump / ref, 2) if ref > 0 else 0.0
    # pitch: just before the crossfade against just after the join
    cents = None
    if hz and yin is not None:
        pw = int(max(0.2 * sr, 6 * period))
        fmin, fmax = hz * 0.72, hz * 1.4

        def pitch(seg):
            f = yin(seg, sr, fmin, fmax) if len(seg) >= pw else None
            return 1200 * np.log2(f / hz) if f else None

        p0, p1 = pitch(m[e - n - pw:e - n]) if e - n - pw >= 0 else None, pitch(m[s:s + pw])
        if p0 is not None and p1 is not None:
            cents = abs(p1 - p0)
            # what the recording itself moves between neighbouring stretches
            own = [pitch(m[i:i + pw]) for i in range(s, e - n - pw, pw)]
            moves = [abs(u - v) for u, v in zip(own, own[1:]) if u is not None and v is not None]
            allow = max(PITCH_CENTS, min(PITCH_MOST, float(np.percentile(moves, 90)) + 5.0)) if len(moves) >= 3 else PITCH_CENTS
            got["pitch_cents"] = round(cents, 1)
            got["pitch_allowed"] = round(allow, 1)
    if bump > BUMP_DB:
        return f"the level moves {bump:.1f} dB at the join (at most {BUMP_DB:g})", got
    if abs(step) > STEP_DB:
        return f"the level steps {step:+.1f} dB at the join (at most {STEP_DB:g})", got
    if ref > 0 and jump > CLICK * ref:
        return f"a click at the join ({jump / ref:.1f} times the largest step in the loop, at most {CLICK:g})", got
    if cents is not None and cents > got["pitch_allowed"]:
        return f"the pitch jumps {cents:.0f} cents at the join (at most {got['pitch_allowed']:g})", got
    held_bump, held_db = held(m, sr, s, e)
    got["held_bump_db"], got["held_db"] = round(held_bump, 2), round(held_db, 2)
    if held_bump > HELD_BUMP_DB:
        return f"in a {HELD_S:g} s note the level near the joins is {held_bump:.1f} dB outside the level of the rest (at most {HELD_BUMP_DB:g})", got
    if abs(held_db) > HELD_DB:
        return f"in a {HELD_S:g} s note the level at 18-19 s is {held_db:+.1f} dB from the level at 2-3 s (at most {HELD_DB:g})", got
    return None, got


def find_loop(x, sr, hz=None, max_frames=None, yin=None):
    """A loop in the recording `x` (frames x channels) of a held note at `hz`.

    Returns (audio, (start, end), facts) or (None, None, why). The audio ends just after the
    loop and has the crossfade in it; `end` is the first frame after the loop. `max_frames`:
    the loop ends at or before this frame. `yin(seg, sr, fmin, fmax)` reads a pitch in Hz."""
    st = steady(x, sr)
    if st is None:
        return None, None, "no steady part"
    a, b = st["a"], st["b"]
    if max_frames:
        b = min(b, int(max_frames) - AFTER)
    if b - a < MIN_STEADY_S * sr:
        return None, None, f"the steady part is {max(0, b - a) / sr:.2f} s (at least {MIN_STEADY_S:g} s is needed)"
    m = x.mean(axis=1)
    why = None
    # every loop found is tried, the best first, each with its crossfade and with shorter ones.
    # Sides that are not in step need time to change places: no crossfade under MIN_FADE_S.
    for ends_db in ENDS_DB:
        found, cap = candidates(m, sr, a, b, ends_db)
        for score, s, e, match in found:
            n, in_step = fade_frames(m, sr, s, e, cap, match)
            n = min(n, s - a)
            least = int((0.03 if in_step else MIN_FADE_S) * sr)
            for n in (n, n // 2, n // 4):
                if n < least:
                    break
                y = bake(x, s, e, n)
                problem, got = check(y, sr, s, e, n, hz, yin)
                if problem is None:
                    got.update(loop_s=round((e - s) / sr, 3), fade_ms=round(n / sr * 1000), match=round(match, 3), in_step=in_step, steady_s=round((b - a) / sr, 2))
                    return y, (int(s), int(e)), got
                why = why or problem
    return None, None, why or f"no two places in the steady part ({(b - a) / sr:.1f} s) match in level within {ENDS_DB[-1]:g} dB"
