# roll: change the notes of a note clip one by one

<!-- test-setup: track add sub -->
<!-- test-setup: track set sub instrument="Sub" -->
<!-- test-setup: clip sub 25-28 notes "1 . 3 - | 1 . 5, . | 3 . 5 . | 1 . 3 ." octave=1 -->
<!-- test-setup: clip remove lead 9-16 -->
<!-- test-setup: clip lead 9-16 notes "1 . . . . . . . 6, . . . . . . . ; 3 . . . . . . . 1 . . . . . . . ; 5 . . . . . . . 3 . . . . . . ." octave=4 -->
<!-- test-setup: pattern new verse -->
<!-- test-setup: pattern notes verse bass "1 . - 5," octave=2 -->

`roll <track> <bar[:beat]> [<action>]` works on the note clip that starts there. Alone it lists the
notes. It changes the notes one by one and writes the note text back (topic `notes`).

```
roll sub 25                                    list:   1 1:1  3 beats  1  C1  vel 90 pan -40 fine +15 cents
roll sub 25 add 1:3 D#1 len=1 vel=100          a note by name (D#1) or degree (3, b2'); also pan=, fine=
roll lead 9 add 2:1 1,3,5 len=2                a chord: one note each, voices as needed
roll sub 25 move 2,3 by=0.5 pitch=12           later by half a beat and an octave up
roll sub 25 copy 1-4 by=4                      copies, one bar later
roll sub 25 set 1-4 vel=110,90,100,80          one value for all or one per note
roll sub 25 set 2,3 pan=-40,40 fine=15         pan -100 to 100 (% may follow), fine in cents (c may follow)
roll sub 25 set 1 release=64                   release velocity 1 to 127 (release=0 is the default); add takes it too
roll sub 25 set 2 len=0.75 note=G1 mute        also at=, unmute, slide, noslide
roll sub 25 slice 1 1:2.5                      cuts note 1 in two at 1:2.5
roll sub 25 remove 3                           (or delete)
roll pad 9 strum all by=0.125 dir=down         chord notes start 0.125 beat apart, high to low; up is low to high
roll lead 9 arp 1-3 dir=updown rate=1/8        a chord (notes that start together) as a run; up, down, updown, random
roll lead 9 arp all dir=random seed=7          the same seed always gives the same run (seed defaults to 1)
roll lead 9 quantize all grid=1/16 strength=50%  starts only; len moves the ends too
roll lead 9 chop all parts=4                   each note in 4 equal parts (2 to 64); or grid=1/8 cuts at every grid line
roll lead 9 legato all                         each note runs to the start of the next one that starts later
roll lead 9 humanize all time=0.0625 vel=10 seed=3  starts move up to 0.0625 beat, velocities up to 10, either way
roll lead 9 transpose all pitch=2 oct=-1       semitones and octaves; one of the two is required
roll lead 9 flip all pitch                     mirror around the middle of the pitches; flip all time mirrors in time
roll lead 9 steps all by=-1                    along the scale: one scale note down, still in the key
roll lead 9 stretch 1 by=0.5                   half as long (or by=2), from where the first note starts
roll lead 9 fit all                            notes on a beat go into the chord of the other tracks (topic chords)
roll lead 9 bars 4                             how many bars the text has before it repeats
roll lead 9 lanes                              the clip's controller lanes
roll lead 9 lane cc1                           list one lane's points
roll lead 9 lane cc1 points 0,0 2,64 4,127      the whole lane: beats from the clip start, value, optional curve or hold
roll lead 9 lane cc1 add 1:3 64 curve=-0.5     a point: value 0 to 127; also hold
roll lead 9 lane cc1 set 2 at=1:2.5 to=90      also curve=, line, hold
roll lead 9 lane cc1 remove 1,3                by number from the list
roll lead 9 lane pressure points 0,0 2,127,hold  channel pressure (aftertouch)
roll lead 9 lane pressure:60 points 0,40 1,90  per-note pressure for key 60; also expression:60, brightness:60, vibrato:60
roll lead 9 lane cc74 clear                    takes the lane out
```

`lane` writes a note clip's controller lanes: `cc0` to `cc127` (`cc1` is the mod wheel), `pressure`,
and per key `pressure:<key>`, `expression:<key>`, `brightness:<key>` and `vibrato:<key>`, with `key`
a MIDI note number. Lanes loop with the note text and move and copy with the clip. Each command is one
undo step. `clip=<index>` picks a clip when several start in the same place.
See `docs/model.md`, "Controller lanes".

`chop`, `arp`, `strum`, `legato`, `humanize`, `transpose` and `flip` work on the notes you name
(`all` for every note), and each is one command, so one undo step. `arp` and `strum` only touch
chords: picked notes that start at the same place. `arp` fills the chord's length with notes
`rate=` apart (default 1/16, the same values as quantize `grid=`); the last note is cut short at
the chord's end. `strum` keeps each note's end, so the later notes get shorter, and refuses an
offset longer than a note. `legato` also shortens a note that overlaps the next one. `humanize`
and `arp ... dir=random` use a seeded generator: the same line and seed give the same notes, and
the result is written into the note text (velocities as `v` marks), not played live. Notes end
inside the clip: `humanize` keeps starts in the clip, and the others refuse a result that would
leave it or the MIDI range.

Notes are numbered from 1 in time order, low to high, as the list shows them. Places are
`bar:beat` in the clip (1:1 is its start), and each bar of the clip is as long as the song bar it
lands on (in a 3/4 bar, beats run 1 to 3.99); lengths and moves are beats. `grid=bar` is the clip's
bar, and is refused in a clip that crosses a time signature change. A note past the end of the
text makes the text longer: it repeats the old notes first, so the rest of the clip sounds the
same. `clip=<index>` picks the clip when several start at that place.

`roll <track> pattern:<name> <action>` edits the notes of a pattern on that track with the same
actions, and every clip of the pattern follows: `roll bass pattern:verse add 1:3 5 len=0.5`. Places are
`bar:beat` in the pattern. `bars` is refused, because the notes are as long as the pattern (use
`pattern set <name> bars=`).
