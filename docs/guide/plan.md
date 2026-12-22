# Plan the song before you write it

Make the choices yourself and start writing. The plan is your own list, not questions for the
user. For a change to a song that exists, keep what the song is unless the user asks otherwise.

## Read the request

Write down, in your own notes, every thing the user's message names. `done` holds the song
against the same message, and the user notices each one that is missing.

- **Parts**: every instrument or sound named ("gated snare", "analog bass", "arpeggio", "choir").
  Each gets its own track and plays for a real share of the song: a named part that plays in
  under a third of the bars is reported.
- **Feel**: the words for mood and energy ("dark", "driving", "laid back", "euphoric"). They decide
  key, tempo, sound choice and how busy the parts are.
- **Length and tempo**: minutes or bars, BPM. Bars = minutes x BPM / beats in a bar (2:08 at
  120 BPM in 4/4 is 64 bars). Set it with `song bars=64`.
- **Genre**: use the one asked for. If it has no file, write the file (topic `genres`); a nearby
  genre in its place gives the wrong drums, tempo and mix targets.

## Plan the sections

A song is sections with different energy, not one loop with tracks switched on and off. Decide,
before any notes:

1. The sections and their bars (`section intro 1-8 verse 9-24 build 25-32 drop 33-48`). Most
   styles move in blocks of 4, 8 or 16 bars. `genre show <id> arrangement` gives the style's own
   order.
2. An energy number from 1 to 10 for each section. The loudest section comes once or twice, and
   something is always held back for it. A build rises into it; a break drops well below it.
3. What each section adds, takes away or changes: which tracks play, which register the lead is
   in, how busy the drums are, how open the filters are. Two sections with the same number still
   differ in at least one of these.
4. Where each named part enters and what it does there.

Sections whose names start with `intro`, `build`, `drop`, `break` or `outro` are checked as that
kind: a build has to rise and a drop has to be bigger than the section before it.

## Decide what makes this song this song

- One hook: a short figure with a rhythm of its own that a listener could sing back. Sketch two
  or three with different rhythms or shapes and keep the one that fits the feel (topic
  `writing`). The examples in this guide show syntax; don't reuse their notes.
- One sound that gives the song its character, chosen and shaped with care (topics `sounds`,
  `synth`).
- A job for every part and a relation to the others: the bass locks with the kick, a second
  voice answers in the lead's gaps, a held sound sits behind short ones. Two parts with the same
  job in the same register fight; change one or leave it out (topic `orchestration`).
- The chords of each section, and where they differ between sections (topic `theory`).

## Take one risk

A plan where every choice is the usual one gives a song nobody remembers. Choose one thing the
style doesn't do, and build a section around it: a chord from outside the key, a bar of another
length (`time`), an instrument from another style, a drum pattern with the backbeat moved, a hook
made from a chopped sample, a section with no drums where one is expected. One or two is a song
with a character; five is noise. Write in your notes what it is and why it fits the feel, and
keep it when a check only says that it is unusual.

When the session or the user's references show earlier songs, don't fall back on the same lead
sound, hook rhythm and chord movement. Don't open other projects only to compare.

## Before `done`

Read your notes and sound choices against the request once more: does every named part play, is
the hook there, does each section do what the plan said? A clean `levels` report doesn't answer
these; only reading your own song does (`show sections`, `roll <track> <bar>`).
