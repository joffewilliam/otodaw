# Clips: place, move, copy, change, split and merge

<!-- test-skip: clip move hat 9:2.5-9 to 10:2.5 clip=41,44 :: the indexes are a song's own -->

| Command | Example | Does |
|---|---|---|
| `clip <track> <bars> <sample> [loop] [beats=] [start=] [gain=]` | `clip vox 1-8 vox` | Places an audio clip. `loop` repeats the sample to fill the clip. |
| `clip <track> <bars> <sample> notes "<text>" [glide=] [swing=] [accent=] [key=]` | `clip fx 25-40 bass notes "1 . . - \| 1 . 5, ." glide=60ms` | Plays a sample as an instrument. Notes are scale degrees of the song key, or of `key=`; `.` holds, `-` rests, `5,` is the 5th an octave down; velocity, mutes, slides and chords too (topic `notes`). `swing=<50-80>\|none`, `accent="1 .6 .8 .6"\|none`, and `key="E major"\|none` are in topic `notes`. |
| `clip remove <track\|*> [<bars>] [<sample>] [cut]` | `clip remove bass 9-24`, `clip remove * 49-64` | Removes the clips that start in those bars. `*` does every track (tracks with no clips there are skipped, one undo step). `cut` splits the clips that cross the edges of the bars first, so exactly those bars go. `clip <track> [<bars>]` lists them. |
| `clip move <track\|*> <bars> to <bar[:beat]> [track=]` | `clip move drumloop 33 to 37` | Moves the clips that start in those bars. The bar (or `bar:beat`) you name lands on the target; the clips keep their places around it. `track=` moves them to another track. |
| `clip copy <track\|*> <bars> to <bar[:beat]> [track=] [steps=<n>] [octave=<n>] [thin=<percent>] [seed=<n>] [flip]` | `clip copy hat 33-40 to 9`, `clip copy * 9-24 to 33`, `clip copy lead 9-16 to 33 steps=2 thin=25` | Copies clips the same way. `steps`, `octave`, `thin`, `seed` and `flip` change the notes of note clips ("Copies that change the notes" in this topic); audio and pattern clips refuse them, and with `*` they are copied as they are. `*` copies every track's clips in those bars (each stays on its track; `track=` can't go with it). |
| `clip set <track> <bar[:beat]> [beats=] [gain=] [start=] [notes=] [sample=] ...` | `clip set vox 9 sample=vox gain=-3` | Changes one clip: the one that starts there (`clip=<index>` picks one when several do). Also `fade_in=`, `fade_out=`, `octave=`, `glide=`, `vel=`, `release=`, `swing=`, `accent=`, `key=`, `loop`, `noloop`, `reverse`, `noreverse`, `mute`, `unmute`. A muted clip stays in the song and doesn't play. |
| `clip split <track> <bar:beat>` | `clip split pad 13:3` | Splits every clip on the track that plays across the point. The parts play the same as the clip did. |
| `clip=<index,...>` on `clip move`, `copy`, `remove`, `split` | `clip move hat 9:2.5-9 to 10:2.5 clip=41,44` | Takes only those clips (indexes from `clip <track>`). Each must be one the command takes without it. The editor names every clip this way. |
| `consolidate clip=<index,...>` | `consolidate clip=3,4,7` | Renders the audio clips of one track into one new sample and puts one clip in their place, as one undo step. The render has each clip's gain, fades, stretch, reverse, loop and start, and the tempo of its bars; it has nothing of the track (no effects, fader, pan, sends or automation). Clips of the track that aren't picked stay. The new clip runs from the first bar of the picked clips to the last bar any reaches. The sample is `<track>_consolidated` in `samples/consolidated` (beside a loose song: `<song>.consolidated`). Refuses note clips, clips on more than one track and a frozen track, with the reason. |

Note text is in topic `notes`. Stretch, warp, transpose, crossfade and takes of audio clips are in
topic `audio_clips`.

`consolidate clip=3,4,7` renders audio clips of one track into one clip (no effects, fader or sends in it). Use it before heavy chops, or to lighten a song with many clips.

## Copies that change the notes

`clip copy` of note clips takes options that change the copies. The result is ordinary note text,
so the song file and the piano roll treat it like any other note clip.

| Option | Does |
|---|---|
| `steps=<n>` | Moves each note up or down n scale degrees in the key at its destination. A note between scale notes keeps its distance above the scale note under it. |
| `octave=<n>` | Moves the clip n octaves up or down. |
| `thin=<percent>` | Removes that percent of the notes that play, the weakest and most off-beat first. The first note of each bar stays. The same input always gives the same result; `seed=<n>` picks a different result among notes that are otherwise alike. |
| `flip` | Plays the pitches of the copied notes backwards, keeping each note's place, length and velocity. Clips copied together count as one phrase. `roll ... flip` is a different thing: it mirrors notes around the middle of their pitch range. |
