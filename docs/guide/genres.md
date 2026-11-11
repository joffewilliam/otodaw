# Genres

| Command | Example | Does |
|---|---|---|
| `genre`, `genre show <id> [<part>\|all]`, `genre template`, `genre check <id>` | `genre show deep_house`, `genre show deep_house drums` | Lists the genres, shows one, gives the format and folder for a new one, or tests a new file. `genre show <id>` is a summary that names the parts of the file; `<part>` prints one part in full, `all` the whole file. |

Use the genre the user asks for. Never use another genre in its place.

Keep reusable genre guidance separate from individual composition choices. A previous project's
key, preset, exact progression or melody shape is not a rule for every future song. If an existing
file mixes them, treat the project-specific details as examples unless the current brief calls for
them. When writing a genre file, record supported stylistic habits and their flexibility; keep
this song's decisions in the song and turn summary. Do not fill research gaps with personal
defaults that later become mandatory. The user's requested blend takes precedence.

1. Run `genre` to see which genres have a file. Run `genre show <id>` before you write any parts,
   and follow that file's tempo, drums, bass, harmony, layers, arrangement and mix.
2. If the genre isn't listed, look it up on the web: tempo, drum patterns, bass, chords, usual
   sounds, song structure and loudness. Use several sources and name them in `[sources]`.
3. Run `genre template`. Write the file where it says, with lower-case letters, digits and `_` in
   the name. Write "unknown" where the sources don't say. Leave `[measured]` and `[references]`
   empty.
4. Run `genre check <id>` and fix what it lists. Then run `song genre=<id>`.

`synth` needs recipes, and only riddim has them. Other genres use samples, plugins and the
built-in instruments. With no `[measured]` data, `measure` skips its comparison with the genre.
