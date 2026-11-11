<!-- word-bank -->
# Word bank

`words` is there only on machines set up for it. It cuts vocals into one playable file per word,
so you can write new lines from those words and place them in a song.

1. `words add "<file, folder or YouTube link>"` queues sources. Add `raw` to skip separating the
   vocals. The work runs in the background, one source at a time.
2. `words` lists each source and its status: queued, downloading, separating, transcribing,
   cutting, ready or failed. Only ready sources have words.
3. `words vocab` lists every word and its number of takes. `words vocab b` lists the words that
   start with b. Add `source=<s>` for one source.
4. Write lines using only listed words.
5. `words place <track> <bar[:beat]> "<line>" [step=1/8] [source=<s>] [tune] [seed=<n>] [level=off]
   [fit=start]` puts one word per step on a track as ordinary audio clips, in one undo step.

In a line, `-` is a rest and `word#3` picks take 3. Repeats of a word use different takes, the
same way every time; `seed=` picks another order. If a word doesn't exist, nothing changes and the
error names it with close matches.

`tune` moves each word with a clear pitch to the nearest note in the song's key and leaves the
rest alone. A line longer than the song runs on, makes the song longer, and reports where it
ended.

`words place` does three things by default and reports each one:

- **Level.** It sets each clip's `gain_db` so the sounding part of the word reaches -20 LUFS, so
  words from different songs match. The boost stops at +12 dB and keeps the peak under -1 dBFS.
  `level: gains -2.1 to 6.7 dB, 0 held by the limit` gives the range. `level=off` leaves the gain
  at 0.
- **Joins.** A word longer than the gap to the next word plays 40 ms past the next word's start,
  then fades out over 10 ms (20 ms on a take with rough edges). A word followed by a rest keeps its
  natural tail up to the next word. `12 words shortened by 4 to 245 ms` gives the cost, and
  `9 words run past their step` counts the words too long for the step. If either number is
  high, use a larger `step=`.
- **Beat.** Each clip starts early enough that the first strong syllable of the word lands on
  its step. The move is at most 120 ms and half a step. At the very start of the song the clip
  is trimmed with `start=` instead. `fit: started 4 to 120 ms early, 14 held by the limit` gives
  the range; a held word's strong syllable lands late by what the limit kept back. `fit=start`
  starts each clip on its step.

`words find <word>` lists a word's takes, the most confident first (clean edges count a little),
with id, source, time, length, pitch and confidence. Words under 0.5 confidence stay hidden from `vocab` and `find` unless you add `all`.
`words remove <source>` deletes a source.
<!-- /word-bank -->
