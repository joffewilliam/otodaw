# Slices of a sample

Slice points are kept as a `chop at <seconds> ...` edit on the sample. A `slice`
command replaces the sample's last `chop` edit in its place, or adds `chop at` at the end, and is
one undo step. Slice n starts at point n; slice 0 starts at 0. The sampler in slice mode plays
slice n on the key n above `First slice key` (60, C4, by default).

| Command | Does |
|---|---|
| `slice <sample>` | Lists the slices with their start in seconds and a few words about each (below). |
| `slice <sample> onsets [<dB>]` | Slices at the hits (the `chop onsets` detector, default 9 dB) and keeps the points. |
| `slice <sample> equal <n>` | n slices of the same length (1 to 128). |
| `slice <sample> add <time>` | A new slice start (`0.5s`, `200ms`, `2b`), at least 1 ms from the others. |
| `slice <sample> move <n> <time>` | Moves the start of slice n (not 0), between its neighbours. |
| `slice <sample> remove <n>` | Joins slice n to the one before it. |
| `slice <sample> clear` | Takes the `chop` edit out. |
| `slice <sample> set <n> [pitch=<semitones>] [gain=<dB>] [reverse\|forward]` | What slice n plays with: pitch -24 to 24, gain -60 to 12 dB, reverse. Stored on the sample as `slices = [{ slice = 2, pitch = 3.0, gain_db = -2.5, reverse = true }]`; the defaults (0, 0, forward) are never written. A clip on `<sample>.n` and the sampler in slice mode play them. `add` and `remove` move the settings of the slices after them; `onsets`, `equal` and `clear` drop them. |

A change that would leave a clip or an instrument on a slice past the last one is refused.

`sample` and `synth` with a `chop`, `slice <sample>`, and `slice <sample> onsets` or `equal` describe
each slice, measured on the chopped audio after every edit, so you can pick a slice without
hearing it:

```text
bongo: 17 slices
 0  0.000 s  low hit, loud
 1  0.227 s  high hit, quiet
 2  0.455 s  mid tail, quiet
```

- `low`, `mid` or `high`: half of the slice's energy is below 300 Hz, between 300 Hz and 2 kHz, or
  above 2 kHz.
- `hit` or `tail`: the level jumps at least 6 dB in the slice's first half, to near its loudest,
  or it doesn't (a sound that started earlier and goes on, or a slow fade in).
- `loud` or `quiet`: within 6 dB of the sample's loudest slice, or below that.
- `silent`: the peak is under -60 dBFS.
- A slice with its own `slice set` is measured as it plays. With more than 32 slices the first line
  counts each kind and the list stops at 32.
