# Genres

A genre file holds what a style does: tempo, drums, bass, harmony, layers, arrangement, mix and
measured numbers from reference tracks. `measure`, `levels` and `done` compare the song with the
file of the song's genre.

| Command | Example | Does |
|---|---|---|
| `genre` | `genre` | Lists the genres that have a file. |
| `genre show <id>` | `genre show deep_house` | A summary: tempo, key habits, the main rules, and the names of the file's parts. |
| `genre show <id> <part>` | `genre show deep_house drums` | One part in full: `meta`, `tempo`, `drums`, `bass`, `harmony`, `melody`, `layers`, `arrangement`, `mix`, `rules`, `creativity`, `measured`, `references`, `checks`, `sources`. `all` gives the whole file in parts of up to 20,000 characters: `all` is part 1, `all 2` the next; the summary says how many. Ask for the parts you need first. |
| `genre template` | `genre template` | The format of a genre file and the folder it goes in. |
| `genre check <id>` | `genre check deep_house` | Tests a file and lists what is wrong in it. |
| `song genre=<id>` | `song genre=deep_house` | Sets the song's genre. |

## Use the file

1. Run `genre show <id>` before any parts.
2. Before you write a kind of part, read its part of the file: `genre show <id> drums` before the
   drums, `bass` before the bass, `harmony` and `melody` before chords and hook, `layers` for
   which tracks a full section has, `arrangement` for the sections, `mix` before mixing.
3. The file's habits make the style known: keep its tempo, its groove and its mix. The rest is
   yours. Break one habit on purpose, where the listener notices it. The user's own words come
   first where the file differs.

A file's key, preset or exact chord progression from one earlier song is an example, not a rule.

## Two styles in one song

For "jazz chords over drill drums", or a style that mixes others, set `song genre=` to the one that
gives the drums and the bass, because the mix is checked against it. Take one or two whole layers from the other (`genre show
<id> harmony`), not a little of everything. Both parts keep one tempo and one swing.

## When the genre has no file

Use the genre the user asked for. A nearby genre in its place gives the wrong tempo, drums and
mix targets, and the user asked for the other one. Write the file:

1. Look the genre up on the web when you have a web tool: tempo range, drum patterns, bass, chords,
   usual sounds, song structure, loudness. Use several sources and name them in `[sources]`. With
   no web tool, write what you know and put "from memory" in `[sources]`.
2. Run `genre template`. It prints the format and the folder.
3. Save the file with the `save_file` tool as `<folder>/<id>.toml`. The id is lower-case letters,
   digits and `_` (`synthwave`, `uk_garage`). Write "unknown" where you don't know. Leave
   `[measured]` and `[references]` empty: they hold numbers measured from real tracks.
4. Run `genre check <id>` and fix what it lists. Then `song genre=<id>`.

Write habits of the style and how fixed each one is. Keep this song's own choices (its key, its
hook, its presets) in the song, not in the genre file.

With no `[measured]` numbers, `measure` skips its comparison with the genre, and the band checks
of `levels` and `done` use limits that hold for every measured genre.

## `[checks]`

A genre file can change what `done` and `levels` expect, when the style really differs:

| Key | Means |
|---|---|
| `loop_bars_max = 32` | How many bars every track may loop the same 1, 2, 4 or 8 bars (16 by default; 0 turns the check off). |
| `new_bars_min_percent = 10` | The least share of bars that must be new (20 by default). |
| `same_bars_max = 32` | How many bars may keep the same level, brightness and tracks (16 by default). |
| `drums = false`, `bass = false` | The style has no drums, or no bass. |
| `mono = true` | The style is meant to be mono. |
| `drums_over_pitched_max_db = 3` | The most the drum tracks may measure over all the pitched tracks together (9 by default; 0 for a song of mostly orchestral instruments). |
| `drums_under_pitched_max_db = 3` | The most the drum tracks may measure under all the pitched tracks together in the usual bar both play (6 by default; a song of mostly orchestral instruments is not judged). |
| `drum_loop_bars_max = 16` | How many bars in a row the drums may play the same 1 or 2 bars with no fill and no change (8 by default; 0 turns the check off). |

Set them for what the style is (ambient has no drums; minimal techno loops longer), never to get
one song past a check. Of the shipped genres, `deep_house` allows 32-bar loops (its DJ intros and
outros), and `lofi_hip_hop` allows 32-bar loops with 10% new bars (one loop carries the track);
`genre show <id> checks` gives a file's table.
