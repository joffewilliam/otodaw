# Working with the user in the editor

<!-- test-skip: note answer 3 "took the hats down 3 dB" :: needs a note from the user -->

| Command | Example | Does |
|---|---|---|
| `changes` | `changes` | What the user (or another agent) changed since your last `changes`. |
| `notes [all]` | `notes` | Reads the user's new notes and marks them read. `notes all` lists every note. |
| `note answer <id> "<text>"` | `note answer 3 "took the hats down 3 dB"` | Answers a note. |
| `offer`, `option`, `offer end` | see "Offers" in this topic | Offers 2 to 6 versions of a sound for the user to pick. `offer remove <name>` takes one back. |
| `picks` | `picks` | Reads the user's picks. |

The user edits the same song in the editor while you work (docs/editor.md, part 4).

**Each turn:**

1. Start with `changes`, `notes` and `picks`. After a batch, a line such as
   `2 new notes, 1 pick, 3 hand edits: run notes, picks, changes` says something is waiting.
2. Do the work. Answer each note with `note answer <id> "<text>"`.
3. End with `done "<summary>"`. It commits the song file and its notes and options files, with the
   summary as the commit message. Nothing is pushed.

**Rules:**

- Treat the user's hand edits as direction. If they took one hat down 3 dB, carry that to the
  similar places.
- Change a user edit only when you need to, and say why in `done`.
- Never put back a user edit without saying so. If you change something the user changed since your
  last `done`, the command says `you changed <what> at <time> (<detail>)`; mention it in `done`.

**Notes.** The user writes notes in the editor (`<song>.notes.toml` beside the song). `notes` shows
the new ones and marks them read:

```text
1 new note:
  [3] (bars 33-40; hat) hats too loud in the drop
```

**Offers.** When offering alternatives, make 2 to 6 versions with meaningfully different choices
around the relevant musical decision. Keep a strong default and continue working. A reverb or
level comparison is useful for ambience or balance, but doesn't demonstrate a distinct lead or
composition. The user hears each version in the editor and picks one, or None. Each `option` line
holds one command; repeat the
number for an option with several commands (the label can be left off on the repeats). `current`
means the song as it is now.

```
offer bass "Bass for the drop" drop
option 1 "Squashed" fx bass add ott depth=50%
option 1 track set bass vol=-3
option 2 "Octave up" clip set bass 9 octave=3
option 3 "As it is" current
offer end
```

`offer end` tries each option on a copy of the song; if one fails, the offer is not saved and the
error names the option and the command. Offers live in `<song>.options.toml`. `picks` shows the
user's picks; the picked option is already applied to the song. Undo of a pick puts the song back
and opens the offer again. `offer remove <name>` takes an open offer back.
