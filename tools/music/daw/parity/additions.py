"""What the Rust model has that daw.py does not, and how parity.py compares around it.

The Rust model (editor/model, run as daw-rs) is the reference. New commands are added there only;
the Python command code (daw/commands.py) is frozen and will retire, but song.py and the renderer
still read every song field. So the two sides differ in a known list of places. This file is that
list. parity.py applies it to the daw-rs output (and, for commands.log, to the daw-rs file text)
before the line-for-line compare. Every other line still has to match exactly.

Each rule names the command it covers, says where it applies and does one thing to a Rust line:

  drop      the line belongs to a Rust-only command, subcommand or example: it is left out
            (matched as a whole line, exact text);
  rewrite   the Rust line is Python's line plus a Rust-only option: it becomes Python's line
            (matched as a whole line, exact text, both sides written out below);
  desc      a help description is Python's description with Rust-only passages added: the
            passages are written out below; Python's description with them put in must equal
            the Rust line exactly, and then the line becomes Python's.
  replace   a Rust-only part inside a line (an error's list of subcommands or options) is swapped
            for Python's: (Rust text, Python text, text the line must also contain). The Rust text
            must be in the line once; the rest of the line is not touched.

Where: "overview" (the `help` list), "help:<command>" (the block of `help <command>`) or "any".

Lines a rule changes or drops are counted, and parity.py prints the count of every rule at the end.
When Rust-only text changes (a new example, a new option, a reworded passage), the compare fails
until this list says so. That is on purpose: edit the lists below, nothing else.

Rust-only commands are not compared with Python at all. They run in parity/rust_only/*.txt
(see rustonly.py).
"""
from __future__ import annotations

import re
from collections import Counter
from dataclasses import dataclass, field


@dataclass(frozen=True)
class Rule:
    id: str
    command: str
    where: str
    kind: str                                    # drop | rewrite | desc | replace
    what: str
    lines: tuple = ()                            # drop: lines; rewrite: (rust, python); replace: (rust, python, needs)
    edits: tuple = ()                            # desc: (python passage, rust passage) pairs


def _p(*pairs):
    return tuple(pairs)


# ---------------------------------------------------------------- Rust-only text
# roll: a command only the Rust model has
OVERVIEW_ROLL = "  roll <track> <bar[:beat]> [clip=<index>]"

# favourite and tag: the user's own stars and tags on library samples
OVERVIEW_FAVOURITE = "  favourite <library id> [off]"
OVERVIEW_TAG = "  tag add <library id> <word> [<word> ...]"

# pattern: named patterns (the channel rack)
PATTERN_DESC = (
    "Place a repeated pattern over bars from one line. Steps:",
    "Named patterns (the channel rack) and one-shot placement. A named pattern is a loop of hits on a step grid "
    "(1/4, 1/8, 1/16, 1/32 or triplets 1/4T to 1/32T) for 1 to 64 bars. Each row plays one song sample on one "
    "plain track: x is a hit, x@80 a hit at velocity 80 (127 is x, 0 dB; velocity sets the clip's gain; marks after a hit set its pan and pitch: p-40 pans 40% left (-100 to 100), t7 raises it 7 semitones (-24 to 24, two decimals; the sample plays faster or slower), f800 filters that hit alone through a low-pass at 800 Hz (20 to 19999) and q4 sets its resonance (0.5 to 12, needs an f), as in x@80p-40t7f800q4), - is a "
    "rest. A hit plays until the next hit of its row. swing (50 is straight, 66.7 is triplet) delays every "
    "second step; a row with swing=<50-80> on pattern row uses its own swing instead (swing=none goes back to the pattern's). sig= is the pattern's time signature, one for every bar (3/4) or one per bar (3/4,4/4): a bar has as many steps as fit its beats (12 sixteenths in 3/4 or 6/8, 14 in 7/8; a grid that does not fit the bar is refused), and the pattern can only sit on bars of that length. pattern place puts the pattern on the playlist as plain audio clips, one per hit; later "
    "changes to the pattern (row, set) make the placed clips again, so every placement follows. A clip you "
    "moved or changed by hand is left as it is. pattern unplace takes a placement back; pattern remove deletes "
    "the pattern (clips: and its placed clips). pattern notes gives a track notes in the pattern, as note text one pattern long (a track with an instrument plays them; on another track sample= names the sample); the piano roll edits them, and so does roll <track> pattern:<name>. pattern clip puts the pattern on the playlist as one block on <track>: <bar> plays one pass, <bar>-<bar> fills those bars, loop repeats the pattern inside the clip, start= is the beat of the pattern it starts at. A block plays every row and note part on its own track, so editing the pattern changes every clip of it. pattern trim moves a block's edges: left= (beats, more than 0 cuts, less than 0 adds), beats= (the length), start= and loop=on|off. clip move, copy and remove work on blocks too. pattern unique turns one block into its own copy of the pattern (name= names it). One-shot placement of a line over bars: pattern <track> <bars> "
    "<sample> \"<steps>\". Each bar of the line spreads over the song bar it lands on, so it follows time signatures (3/4, 6/8, 7/8) and signature changes; a bar may also have as many steps as the signature\'s top number (7 in 7/8). Steps:")
PATTERN_USAGES = (
    "  pattern new <name> [bars=1] [step=1/16] [swing=50] [sig=4/4] [from=<pattern>]",
    "  pattern clone <name> <new name>",
    "  pattern rename <old> <new>",
    "  pattern set <name> [bars=] [step=] [swing=] [sig=]",
    "  pattern row <name> <track> [\"<steps>\"] [sample=<sample>] [swing=<50-80>|none] [remove]",
    "  pattern notes <name> <track> [\"<notes>\"] [sample=<sample>] [octave=1] [remove]",
    "  pattern clip <name> <track> <bar[-bar]> [loop] [mute] [start=<beats>] [beats=<beats>]",
    "  pattern trim <track> <bar[:beat]> [clip=<index>] [left=<beats>] [beats=<beats>] [start=<beats>] [loop=on|off]",
    "  pattern unique <track> <bar[:beat]> [clip=<index>] [name=<new name>]",
    "  pattern place <name> <bar> [times=1]",
    "  pattern unplace <name> <bar>",
    "  pattern remove <name> [clips]",
    "  pattern [list]",
)
PATTERN_EXAMPLES = (
    "  pattern new beat bars=1 swing=58",
    "  pattern row beat kick sample=kick \"x - - - x - - - x - - - x - - -\"",
    "  pattern row beat hat \"x@60 - x@90 - x@60 - x@90 - x@60 - x@90 - x@60 - x@90 -\"",
    "  pattern place beat 1 times=8",
    "  pattern set beat swing=62",
    "  pattern notes verse bass sample=bass \"1 . - 5, | 1 - 3 .\" octave=2",
    "  pattern clip verse lane 9-16 loop",
    "  pattern trim lane 9 left=2",
    "  pattern unique lane 13",
    "  roll bass pattern:verse add 5 2 0.5",
)
PATTERN_ONE_USAGE = "  usage: pattern <track> <bars> <sample> \"<steps>\" [loop] [gain=] [step=1/8] [add]"
HELP_SUFFIX = "  (help pattern)"

# fx: bypass, enable, move
FX_DESC = (
    ("in chain order. Effects:",
     "in chain order. key takes a comp's or gate's key, or a plugin's aux input, from another track (Rust only). bypass keeps an effect in the chain but the audio passes it by (the chain shows it as "
     "`... bypass`); enable undoes that. move puts an effect at another place; automation follows the "
     "effect. Effects:"),
    # the engine's own effects in song fx strings: Python reads and writes them, renders with --engine rust
    ("transient, gain.",
     "transient, gain, limiter, flanger, phaser, pitch, plate, convolution, vocoder, spectrum, tremolo, autopan, midside, stepgate, tape, multiband, splitter, pitchfix."),
    # plugins (fc1b9cc): add plugin, set on a plugin
    ("replaces the effect.",
     "replaces the effect. add plugin puts an installed VST3 or CLAP effect in the chain (plugins lists them; "
     "format= picks one when both are installed). set on a plugin (its place in the chain, or instrument for the "
     "track's instrument plugin) takes parameters by id or name with plain values (the plugin's own range) or n% "
     "of the range; default goes back to the value in its state. preset= loads a factory preset; state= a saved "
     "state file."),
)
FX_USAGES = (
    "  fx <track> key <n|effect|instrument> <key track|off>",
    "  fx <track> bypass <n|effect>",
    "  fx <track> enable <n|effect>",
    "  fx <track> move <n|effect> to <n>",
    # plugins (fc1b9cc)
    "  fx <track> add plugin \"<name or id>\" [format=vst3|clap] [at=<n>]",
    "  fx <track> set <n|instrument> <param id or name>=<value|n%|default> ... | preset=<name> | state=<file>",
)
FX_EXAMPLES = (
    "  fx pad key comp kick",
    "  fx bass_a bypass 2",
    "  fx bass_a move ott to 1",
    # plugins (fc1b9cc)
    "  fx lead add plugin \"Surge XT Effects\"",
    "  fx lead set 2 Mix=50%",
    "  fx lead set instrument \"Filter 1 Cutoff\"=0.4",
)

# plugins (fc1b9cc, "Song model: plugin effects, plugin instruments and plugin automation"):
# the `plugins` command, `find plugin`, automate on plugin parameters, instrument=plugin: on a track
OVERVIEW_PLUGINS = "  plugins [<words>]"

# tempo and signature: tempo changes and time signatures
OVERVIEW_TEMPO = "  tempo <bar> <bpm> [ramp]"
OVERVIEW_SIGNATURE = "  signature <bar> <n>/<d>"
OVERVIEW_MARKER = "  marker <bar> <name>"
# time: whole-bar edits of song time (the playlist's time selection)
OVERVIEW_TIME = "  time delete <bar> to <bar>"
# slice: the sampler's slice editor; its points are a `chop at` sample edit, which daw.py's help
# for `sample` does not list (edit.py reads and plays it)
OVERVIEW_SLICE = "  slice <sample> [onsets [<dB>] | equal <n> | add <time> | move <n> <time> | remove <n> | clear | set <n> [pitch=<semitones>] [gain=<dB>] [reverse|forward]]"
# ungroup: the playlist's Ungroup (a group's tracks out to where it fed, the group removed)
OVERVIEW_UNGROUP = "  ungroup <group>"
# outputs: a plugin's extra output buses as mixer strips
OVERVIEW_OUTPUTS = "  outputs <track> [<n|effect|instrument>] on|off"

# eq: the bands of a track's eq
OVERVIEW_EQ = "  eq <track> add <mode> <freq> [<gain>] [q=] [slope=] [fx=<n>]"
OVERVIEW_EXPORT = "  export midi <file> [<bars>]"
# consolidate: audio clips of one track rendered into one sample and one clip
OVERVIEW_CONSOLIDATE = "  consolidate clip=<index,...>"
OVERVIEW_REPEATS = "  repeats [<bars>|<section>|all]"
# apply: a sample's edits written into a new file and a new song sample
OVERVIEW_APPLY = "  apply <sample> [<new name>]"
# template: songs kept as starting points
OVERVIEW_TEMPLATE = "  template save <name> [force]"
SAMPLE_DESC = (
    ("reverse, chop beats <n> | chop onsets, layer <sample>",
     "reverse, chop beats <n> | chop onsets | chop at <time> ..., layer <sample>"),
    # gain, silence and part (feat/sample-editor-clip-menu): edits only the Rust engine builds
    ("normalize [dB], resample synth",
     "normalize [dB], gain <dB>, silence <a> <b>, part <a> <b> reverse|gain <dB>|normalize [dB]|fade in|fade out, resample synth"),
)
AUTOMATE_USAGE = ("  automate <track> <param> <bar:value> [<bar:value> ...] [fx=<n>|instrument]",
                  "  automate <track> <param> <bar:value> [<bar:value> ...] [fx=<n>]")
AUTOMATE_ERROR_USAGE = ("  usage: automate <track> <param> <bar:value> [<bar:value> ...] [fx=<n>|instrument]  (help automate)",
                        "  usage: automate <track> <param> <bar:value> [<bar:value> ...] [fx=<n>]  (help automate)")
AUTOMATE_CLIP_DESC = (" automate clip makes a piece of automation to place on the playlist: it plays instead of the lane "
                      "inside its bars, and holds its first value before it and its last value after it when the parameter "
                      "has no lane. new with points draws one; new with no points turns the lane's range into a clip. move "
                      "and copy put it at a new start; copies are independent, and track=, param= and to_fx= change the "
                      "parameter it moves. trim moves an edge and keeps the points past it, to brings the end, from brings "
                      "the start; stretch moves an edge and scales the points with it. points gives the clip a new point list, "
                      "position:value with positions in bars from its point 0; with none it shows them. Pick a clip by a bar it plays at, or "
                      "clip=<index> (list shows them). A later clip wins where two overlap.")
AUTOMATE_DESC = (
    # curves (feat/automation-curves): ~<curve> or ~hold after a point
    ("straight lines between them. volume and pan",
     "straight lines between them. ~ after a point bends the line to the next one (a curve from -1 to 1: "
     "9:-10~0.5) or holds the value until it (9:-10~hold). volume and pan"),
    ("(fx= picks the effect when two have it). Values take",
     "(fx= picks the effect when two have it). On a plugin (fx=<n> for one in the chain, fx=instrument for the "
     "instrument plugin) the param is a parameter id or name and values are plain or n% of its range. Values take"),
    # LFO lanes (feat/knob-record-lfo): automate ... lfo
    ("Values take units (dB, Hz, kHz, %).",
     "Values take units (dB, Hz, kHz, %). lfo makes the lane move by itself: the value swings depth each way "
     "around center (default: the value it has now) in a sine, triangle, saw, square, random or smooth wave "
     "(random holds a new value each cycle, smooth glides to it; seed= picks other values). The rate is bars a cycle (1/16 to 4) or a speed "
     "like 2Hz. depth=n% is n% of center (of the range on a plugin). phase= starts the wave further into its "
     "cycle, in degrees." + AUTOMATE_CLIP_DESC),
)
AUTOMATE_EXAMPLES = (
    "  automate choir volume 1:0~-0.5 9:-10 13:-10~hold 17:0",
    "  automate lead Mix 1:0 9:1 fx=2",
    "  automate lead \"Filter 1 Cutoff\" 1:20% 9:80% fx=instrument",
    "  automate lead cutoff lfo sine 1/4 depth=50% center=1kHz",
    "  automate pad volume lfo triangle 2 depth=3dB phase=90",
)
# automate clip (feat/automation-clips): clips of automation on the playlist
AUTOMATE_CLIP_USAGE = (
    "  automate clip new <track> <param> <from> <to> [<bar:value> ...] [fx=<n>|instrument]",
    "  automate clip move|copy <track> <param> <bar> to <bar> [clip=<index>] [fx=<n>|instrument] [track=] [param=] [to_fx=<n>|instrument]",
    "  automate clip trim|stretch <track> <param> <bar> to|from <bar> [clip=<index>] [fx=<n>|instrument]",
    "  automate clip delete <track> <param> <bar> [clip=<index>] [fx=<n>|instrument]",
    "  automate clip points <track> <param> <bar> [<position:value> ...] [clip=<index>] [fx=<n>|instrument]",
    "  automate clip list [<track>]",
)
AUTOMATE_CLIP_EXAMPLES = (
    "  automate clip new lead volume 5 9",
    "  automate clip new lead volume 5 9 5:-20 9:-40",
    "  automate clip move lead volume 5 to 9",
    "  automate clip copy lead volume 5 to 13 track=pad",
    "  automate clip stretch lead volume 5 to 11",
    "  automate clip points lead volume 5 0:-20 2:-40~0.5 4:-10",
)
AUTOMATE_LFO_USAGE = ("  automate <track> <param> lfo <shape> <rate> [depth=] [center=] [phase=] [seed=] [fx=<n>|instrument]",)
FIND_DESC = (
    ("The tune column is the semitones to the key.",
     "The tune column is the semitones to the key. find plugin <words> lists installed plugins instead "
     "(as plugins <words>)."),
)
FX_SUBS_PY = "use add, set, remove or clear"
FX_SUBS_RS = "use add, set, remove, bypass, enable, move, key or clear"

# clip: mute, unmute, clip=<index,...>
CLIP_DESC = (
    ("track= puts them on another track. set changes",
     "track= puts them on another track. A muted clip stays in the song and doesn't play (mute, unmute). set changes"),
    ("into two that play the same.",
     "into two that play the same. clip=<index> (or a list, clip=3,7,12) from the clip list limits move, copy, "
     "remove and split to those clips; each must be one the command would take without it. stretch moves an "
     "audio clip's end (to) or start (from) and stretches its sample to fill it, pitch kept; stretch=<times> "
     "(0.25 to 4) on a new audio clip plays its sample that many times as long. crossfade gives two audio clips "
     "that overlap on a track matching fades over the overlap (the clip at the point and the one it overlaps) on "
     "the equal-power curve; fade_curve=linear|equal_power sets a clip's fade curve. name=<text> and color=<#rrggbb> (clip set; an empty value takes it off) name an audio clip and colour it on the timeline; they change no sound. take lists the takes of a "
     "loop recording on a track, picks one take for the whole range (the others mute), or comps: take <group> "
     "<take> <from> to <to> plays that take between the two places and mutes the others there (the takes are "
     "split at the places; later comps change only the mutes); take=<group>:<number> on a new clip makes it a take."
     " transpose=<semitones> shifts an audio clip's pitch and keeps its length (-24 to 24, 0.25 is 25 cent"
     "s). warp makes an audio clip keep its length in beats when the tempo changes: on keeps what it plays"
     " now (bpm= names the tempo of the sample), off plays the sample at its own speed, bpm changes that t"
     "empo. Markers pin seconds of the sample to a beat; between markers the sample stretches. A beat is a"
     " plain number of beats after the sample's first frame, or bar:beat, a place in the song. add, move ("
     "sample= moves it in the sample too), remove and clear change them; detect puts one on each transient"
     " of the sample in place of the old ones (lower dB finds more, default 9; snap= moves each to a note "
     "value). warp=<bpm> and warp_markers=<seconds>:<beat>,... on a new clip set the same."),
    # plugins (fc1b9cc): a note clip on a track with an instrument plugin
    ("plays the sample as an instrument: note text",
     "plays the sample as an instrument (on a track with an instrument plugin it plays the plugin and takes no "
     "sample: clip <track> <bars> notes \"<note text>\"): note text"),
)
CLIP_USAGES = (
    ("  clip <track> <bars|bar:beat|section> <sample> [beats=] [start=] [loop] [gain=] [fade_in=] [fade_out=] [reverse] [mute]",
     "  clip <track> <bars|bar:beat|section> <sample> [beats=] [start=] [loop] [gain=] [fade_in=] [fade_out=] [reverse]"),
    ("  clip remove <track> [<bars>] [<sample>] [clip=<index,...>]",
     "  clip remove <track> [<bars>] [<sample>]"),
    ("  clip move <track> <bars> to <bar[:beat]> [track=] [clip=<index,...>]",
     "  clip move <track> <bars> to <bar[:beat]> [track=]"),
    ("  clip copy <track> <bars> to <bar[:beat]> [track=] [clip=<index,...>] [steps=<n>] [octave=<n>] [thin=<percent>] [seed=<n>] [flip]",
     "  clip copy <track> <bars> to <bar[:beat]> [track=]"),
    ("  clip set <track> <bar[:beat]> [beats=] [gain=] [start=] [notes=] [sample=] [fade_in=] [fade_out=] [octave=] "
     "[glide=] [vel=] [release=] [name=] [color=] [loop|noloop] [reverse|noreverse] [mute|unmute] [clip=<index>]",
     "  clip set <track> <bar[:beat]> [beats=] [gain=] [start=] [notes=] [sample=] [fade_in=] [fade_out=] [octave=] "
     "[glide=] [vel=] [release=] [loop|noloop] [reverse|noreverse] [clip=<index>]"),
    ("  clip split <track> <bar:beat> [clip=<index,...>]",
     "  clip split <track> <bar:beat>"),
)
CLIP_EXAMPLES = ("  clip set pad 13 mute", "  clip set loop 9 name=\"Verse loop\" color=#e0a030", "  clip stretch loop 9 to 11", "  clip crossfade pad 13:3",
                 "  clip set loop 9 transpose=-3.5", "  clip warp loop 9 on bpm=128", "  clip warp loop 9 detect snap=1/16",
                 "  clip warp loop 9 add 1.25s 9:3", "  clip warp loop 9 move 2 6.5",
                 "  clip take vox", "  clip take vox vox_rec1 2", "  clip take vox vox_rec1 3 5 to 7")
# clip stretch: an audio clip's edge moved with its sample stretched (Shift+drag on the playlist)
CLIP_STRETCH_USAGE = ("  clip stretch <track> <bar[:beat]> to|from <bar[:beat]> [clip=<index>]",
                      "  clip crossfade <track> <bar[:beat]> [clip=<index>]",
                      "  clip warp <track> <bar[:beat]> [on [bpm=<n>]|off|bpm <n>] [clip=<index>]",
                      "  clip warp <track> <bar[:beat]> add <time> <beat>|move <n> <beat> [sample=<time>]|remove <n>|clear [clip=<index>]",
                      "  clip warp <track> <bar[:beat]> detect [<dB>] [snap=<note>] [clip=<index>]",
                      "  clip take <track> [<group> [<take> [<bar[:beat]> to <bar[:beat]>]]]")

# send: pre-fader sends, sends to groups (the loop refusal)
SEND_DESC = (
    ("Send a track (post-fader) to a return track.",
     "Send a track (post-fader) to a return track. pre takes the send before the fader (it ignores the fader, so it "
     "keeps playing when the fader is down; mute still silences it); post is the default. pre or post alone changes "
     "a send that is there. A send can go to any other track, as long as that track does not feed back into the "
     "sending track (a loop is refused). Rust only for a plain target and for a return that sends."),
)
SEND_USAGE = ("send <track> <target track> <dB | off | pre | post> [pre|post]", "send <track> <return> <dB | off>")
SEND_EXAMPLES = ("  send clap verb -14 pre", "  send clap verb post", "  send drums bus -6")
SEND_ERROR = ("send <track> <target track> <dB or off> [pre|post]", "send <track> <return> <dB or off>")

# track: color=, move
# track freeze, unfreeze and bounce: render a track in place
TRACK_FREEZE_TEXT = (
    " freeze renders the track, with its instrument and effects, to a sample in the project and plays that instead, so its plugins and instruments are not run; its fader, pan, sends, sidechain and mute stay live. While it is frozen, edits to what was rendered are refused. unfreeze plays it live again, with nothing lost. bounce replaces the track's clips with one audio clip of the render and takes off its instrument and effects. Freeze, unfreeze and bounce are one undo step each."
)
TRACK_LAYER_TEXT = (
    " layer makes a plain track with no instrument of its own play its note clips on instrument tracks: layer <track> add <child> sends the notes to the child (a track with an instrument), db= sets the child's level (the notes' velocity is scaled by it), keys=<low>-<high> sends only those keys (numbers or note names, C4 is 60) and vel=<low>-<high> only those velocities (1-127); set changes a child, remove takes one out, off ends the layer, and layer <track> lists it. A split is a layer whose children have key ranges. A child keeps its own effects, fader and sends; it plays its own clips too. Layers don't nest and a layer track has no instrument or arpeggiator. arp turns on the arpeggiator of an instrument track: it plays the notes held by the clips (and live input) one at a time on a grid of rate= note values (1/4, 1/8, 1/16, 1/32; add t for triplets, d for dotted) that follows the song tempo, for gate= of each step (0.05 to 1), over octaves= (1 to 4). Modes: up, down, updown, played (the order the notes were played) and random (seed= keeps the order the same every time). arp <track> with options changes the ones given; arp <track> off turns it off. It is off by default. Each layer and arp command is one undo step. Rust only (daw-rs); Python reads and writes the keys and refuses to render them."
)
TRACK_DESC = (
    ("vol is the fader in dB; group=",
     "vol is the fader in dB; polarity=on flips the polarity; stereo= is the stereo separation, -100 (mono) to 100 "
     "(wider), 0 leaves it alone (Rust only); group="),
    ("Add, change, remove or list tracks.", "Add, change, remove, reorder or list tracks."),
    ("to a group track. remove",
     "to a group track. color= is the color the editor draws the track in. instrument=plugin:<name or id> plays "
     "the track's note clips on an installed instrument plugin (see plugins) instead of samples; its note clips "
     "drop their samples; instrument=synth, drums or sampler plays them on a built-in instrument: preset= picks a "
     "synth preset, sample= the sampler's sample, pads=<a>,<b>,... or pad<n>= the drum pads; fx <track> set "
     "instrument <param>=<value> changes it. instrument=none goes back to samples (the note clips need a sample "
     "first). remove"),
    ("also removes its clips.",
     "also removes its clips. move changes the order of the track list (the editor's rows; inside a group, the "
     "order among its tracks)." + TRACK_FREEZE_TEXT + TRACK_LAYER_TEXT),
)
TRACK_USAGES_REWRITE = (
    ("  track set <name> [vol=] [pan=] [polarity=on|off] [stereo=<percent>] [group=|none] [color=#rrggbb|none] [instrument=synth|drums|sampler|plugin:\"<name or id>\"|none] "
     "[preset=] [sample=] [pads=] [format=vst3|clap] [mute|unmute]",
     "  track set <name> [vol=] [pan=] [group=|none] [mute|unmute]"),
)
TRACK_USAGES_DROP = (
    "  track move <name> before|after <track>",
    "  track move <name> first|last",
    "  track freeze <name>",
    "  track unfreeze <name>",
    "  track bounce <name>",
    "  track layer <track> add|set <child> [db=] [keys=<low>-<high>] [vel=<low>-<high>]",
    "  track layer <track> remove <child>",
    "  track layer <track> off",
    "  track layer <track>",
    "  track arp <track> [up|down|updown|random|played] [rate=1/16] [gate=0.8] [octaves=1] [seed=0]",
    "  track arp <track> off",
)
TRACK_EXAMPLES = (
    "  track set kick color=#e0703a",
    "  track move hat before clap",
    "  track freeze bass",
    "  track unfreeze bass",
    "  track bounce bass",
    # plugins (fc1b9cc)
    "  track set lead instrument=plugin:\"Surge XT\"",
    # built-in instruments (feat/builtin-instruments)
    "  track set pad instrument=synth preset=Pad",
    "  track set beat instrument=drums pads=kick,snare,hat",
    # layer and arpeggiator
    "  track layer stack add pad db=-3",
    "  track layer split add bass keys=0-59",
    "  track layer split add lead keys=C4-127",
    "  track arp lead updown rate=1/8 octaves=2",
    "  track arp lead random seed=3",
    "  track arp lead off",
)


RULES: list[Rule] = [
    Rule("help-list-roll", "roll", "overview", "drop",
         "The `help` list has `roll`, a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_ROLL,)),
    Rule("help-list-favourite", "favourite", "overview", "drop",
         "The `help` list has `favourite` (the user's starred library samples), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_FAVOURITE,)),
    Rule("help-list-tag", "tag", "overview", "drop",
         "The `help` list has `tag` (the user's own tags on library samples), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_TAG,)),
    Rule("help-list-plugins", "plugins", "overview", "drop",
         "The `help` list has `plugins`, a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_PLUGINS,)),
    Rule("help-list-tempo", "tempo", "overview", "drop",
         "The `help` list has `tempo` (tempo changes), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_TEMPO,)),
    Rule("help-list-signature", "signature", "overview", "drop",
         "The `help` list has `signature` (time signatures), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_SIGNATURE,)),
    Rule("help-list-marker", "marker", "overview", "drop",
         "The `help` list has `marker` (song markers), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_MARKER,)),
    Rule("help-list-time", "time", "overview", "drop",
         "The `help` list has `time` (delete, insert, split, clear and list whole bars of song time), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_TIME,)),
    Rule("help-list-slice", "slice", "overview", "drop",
         "The `help` list has `slice` (the slice points of a sample), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_SLICE,)),
    Rule("help-list-export", "export", "overview", "drop",
         "The `help` list has `export` (the song's notes as a MIDI file), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_EXPORT,)),
    Rule("help-list-repeats", "repeats", "overview", "drop",
         "The `help` list has `repeats` (which bars repeat an earlier section), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_REPEATS,)),
    Rule("help-list-consolidate", "consolidate", "overview", "drop",
         "The `help` list has `consolidate` (audio clips of one track rendered into one sample and one clip), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_CONSOLIDATE,)),
    Rule("help-list-apply", "apply", "overview", "drop",
         "The `help` list has `apply` (a sample's edits written into a new audio file and a new song sample), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_APPLY,)),
    Rule("help-list-template", "template", "overview", "drop",
         "The `help` list has `template` (save the song as a template, start a song from one), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_TEMPLATE,)),
    Rule("help-list-ungroup", "ungroup", "overview", "drop",
         "The `help` list has `ungroup` (a group's tracks out of it, the group removed), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_UNGROUP,)),
    Rule("help-list-eq", "eq", "overview", "drop",
         "The `help` list has `eq` (the bands of a track's eq), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_EQ,)),
    Rule("help-list-outputs", "outputs", "overview", "drop",
         "The `help` list has `outputs` (a plugin's extra output buses as mixer strips), a command daw.py does not have: its usage line is left out.",
         lines=(OVERVIEW_OUTPUTS,)),
    Rule("help-sample-text", "sample", "help:sample", "desc",
         "`help sample`: the list of edits has `chop at <time> ...` (stored slice points).", edits=SAMPLE_DESC),
    Rule("help-list-automate", "automate", "overview", "rewrite",
         "The `help` list shows the usage of automate with fx=<n>|instrument.",
         lines=(AUTOMATE_USAGE,)),
    Rule("help-list-clip", "clip", "overview", "rewrite",
         "The `help` list shows the first usage of clip, which has the mute option.",
         lines=(CLIP_USAGES[0],)),
    Rule("help-pattern-text", "pattern", "help:pattern", "desc",
         "`help pattern`: the description is about named patterns first and rewords the one-shot part.",
         edits=(PATTERN_DESC,)),
    Rule("help-pattern-usage", "pattern", "help:pattern", "drop",
         "`help pattern`: usage lines of the named-pattern subcommands.", lines=PATTERN_USAGES),
    Rule("help-pattern-examples", "pattern", "help:pattern", "drop",
         "`help pattern`: example lines for named patterns.", lines=PATTERN_EXAMPLES),
    Rule("help-fx-text", "fx", "help:fx", "desc",
         "`help fx`: the description has a passage on bypass, enable and move, and one on plugins "
         "(add plugin, set on a plugin), one on key, and the effect list has limiter, flanger, phaser, pitch, plate, convolution, vocoder, spectrum, tremolo, autopan, midside, stepgate, tape, multiband, splitter and pitchfix.", edits=FX_DESC),
    Rule("help-automate-text", "automate", "help:automate", "desc",
         "`help automate`: the description has a passage on curves (~) and one on plugin parameters.",
         edits=AUTOMATE_DESC),
    Rule("help-automate-usage", "automate", "help:automate", "rewrite",
         "`help automate`: the usage has fx=<n>|instrument.", lines=(AUTOMATE_USAGE,)),
    Rule("help-automate-examples", "automate", "help:automate", "drop",
         "`help automate`: examples for curves, plugin parameters and LFOs.", lines=AUTOMATE_EXAMPLES),
    Rule("help-automate-clip-usage", "automate", "help:automate", "drop",
         "`help automate`: the usage of automate clip.", lines=AUTOMATE_CLIP_USAGE),
    Rule("help-automate-clip-examples", "automate", "help:automate", "drop",
         "`help automate`: examples of automate clip.", lines=AUTOMATE_CLIP_EXAMPLES),
    Rule("help-automate-lfo-usage", "automate", "help:automate", "drop",
         "`help automate`: the usage of automate ... lfo.", lines=AUTOMATE_LFO_USAGE),
    Rule("help-find-text", "find", "help:find", "desc",
         "`help find`: the description has a sentence on `find plugin`.", edits=FIND_DESC),
    Rule("error-automate-usage", "automate", "any", "rewrite",
         "An error that quotes the usage of automate: Rust's has fx=<n>|instrument.",
         lines=(AUTOMATE_ERROR_USAGE,)),
    Rule("help-fx-usage", "fx", "help:fx", "drop",
         "`help fx`: usage lines of bypass, enable and move.", lines=FX_USAGES),
    Rule("help-fx-examples", "fx", "help:fx", "drop",
         "`help fx`: example lines for bypass and move.", lines=FX_EXAMPLES),
    Rule("help-clip-text", "clip", "help:clip", "desc",
         "`help clip`: the description has passages on mute, on clip=<index,...> and on note clips of a plugin track.", edits=CLIP_DESC),
    Rule("help-clip-usage", "clip", "help:clip", "rewrite",
         "`help clip`: usage lines with the mute option or clip=<index,...> (add, remove, move, copy, set, split).",
         lines=CLIP_USAGES),
    Rule("help-clip-examples", "clip", "help:clip", "drop",
         "`help clip`: the examples for mute, stretch, crossfade and take.", lines=CLIP_EXAMPLES),
    Rule("help-clip-usage-stretch", "clip", "help:clip", "drop",
         "`help clip`: the usage of clip stretch, clip crossfade, clip warp and clip take.", lines=CLIP_STRETCH_USAGE),
    Rule("help-track-text", "track", "help:track", "desc",
         "`help track`: the description has passages on color=, instrument=, move, freeze, layer and arp.", edits=TRACK_DESC),
    Rule("help-track-usage", "track", "help:track", "rewrite",
         "`help track`: the usage of `track set` has color=.", lines=TRACK_USAGES_REWRITE),
    Rule("help-track-usage-move", "track", "help:track", "drop",
         "`help track`: usage lines of `track move`.", lines=TRACK_USAGES_DROP),
    Rule("help-track-examples", "track", "help:track", "drop",
         "`help track`: examples for color= and move.", lines=TRACK_EXAMPLES),
    Rule("help-send-text", "send", "help:send", "desc",
         "`help send`: the description has passages on pre, post and sends to groups.", edits=SEND_DESC),
    Rule("usage-send", "send", "any", "replace",
         "The usage of send (the help list, `help send`, an error that quotes it): Rust's has the target "
         "(any track), pre, post and [pre|post].", lines=((SEND_USAGE[0], SEND_USAGE[1], "send <track>"),)),
    Rule("help-send-examples", "send", "help:send", "drop",
         "`help send`: examples for pre and post.", lines=SEND_EXAMPLES),
    Rule("error-send-usage", "send", "any", "replace",
         "An error that quotes the usage of send: Rust's has the target and [pre|post].",
         lines=((SEND_ERROR[0], SEND_ERROR[1], "send <track>"),)),
    Rule("error-fx-subcommands", "fx", "any", "replace",
         "A bad `fx <track> <sub>` lists the subcommands: Python's list plus bypass, enable, move.",
         lines=((FX_SUBS_RS, FX_SUBS_PY, "error: fx "),)),
    Rule("error-usage-help-suffix", "pattern", "any", "rewrite",
         "An error's usage line ends in `(help <command>)` when the command has several usages. Rust has "
         "several for pattern, Python one. (fx and the others have several on both sides.)",
         lines=((PATTERN_ONE_USAGE + HELP_SUFFIX, PATTERN_ONE_USAGE),)),
]
RULES += [
    Rule("error-track-options", "track", "any", "replace",
         "`track add|set` errors list the options: Rust's list has color=.",
         lines=(("use vol=, pan=, group=, color=, mute or unmute", "use vol=, pan=, group=, mute or unmute",
                 "error: unknown track option '"),
                ("use vol=, pan=, group=, color=, mute or unmute", "use vol=, pan=, group=, mute or unmute",
                 "error: nothing to set; use vol="))),
    Rule("error-clip-options", "clip", "any", "replace",
         "`clip` errors list the options: Rust's lists have mute (and unmute for `clip set`), name and color.",
         lines=(("beats, color, fade_curve, fade_in, fade_out, gain, glide, len, name, notes, octave, release, start, stretch, take, transpose, vel, velocity, warp, warp_markers, loop, reverse, mute",
                 "beats, fade_curve, fade_in, fade_out, gain, glide, len, notes, octave, release, start, stretch, take, transpose, vel, velocity, warp, warp_markers, loop, reverse",
                 "error: unknown clip option '"),
                (", loop, reverse, mute", ", loop, reverse", "error: unknown clip option '"),
                (", noreverse, mute, unmute", ", noreverse", "error: nothing to set; options: beats="))),
    Rule("error-clip-usage", "clip", "any", "replace",
         "An error that quotes a clip usage: Rust's has clip= (remove, move, copy, split) or mute.",
         lines=((" [reverse] [mute]  (help clip)", " [reverse]  (help clip)", "  usage: clip <track> "),
                ("clip remove <track> [<bars>] [<sample>] [clip=]", "clip remove <track> [<bars>] [<sample>]", "error: clip remove <track>"),
                ("clip move <track> <bars> to <bar[:beat]> [track=] [clip=]", "clip move <track> <bars> to <bar[:beat]> [track=]", "error: clip move <track>"),
                ("clip copy <track> <bars> to <bar[:beat]> [track=] [clip=]", "clip copy <track> <bars> to <bar[:beat]> [track=]", "error: clip copy <track>"),
                ("clip split <track> <bar:beat> [clip=]", "clip split <track> <bar:beat>", "error: clip split <track>"))),
]
RULE_IDS = [r.id for r in RULES]

# Files only daw-rs writes, matched on the snapshot path (posix): (id, regex). A file listed here
# that only the Rust side has is left out of the compare; on the Python side, or on both, it is
# compared as usual.
RUST_ONLY_FILES = [
    # a pick is one undo step that keeps the options file as it was (commit d43ae6b)
    ("pick-undo-options", re.compile(r"(^|/)\.history/[^/]+/(redo/)?picks/\d+\.toml$")),
]


# ---------------------------------------------------------------- applying
COUNTS: Counter = Counter()


def reset():
    COUNTS.clear()


_PREFIX = re.compile(r"^(\d+): (.*)$")


def _apply(where: str | None, text: str) -> str | None:
    """-> the line to compare, or None to drop it. where: "overview", "help:<command>", or None for
    a line outside a help block ("any" rules only)."""
    for r in RULES:
        if r.where != "any" and r.where != where:
            continue
        if r.kind == "drop":
            if text in r.lines:
                COUNTS[r.id] += 1
                return None
        elif r.kind == "rewrite":
            for rs, py in r.lines:
                if text == rs:
                    COUNTS[r.id] += 1
                    return py
        elif r.kind == "replace":
            for rs, py, needs in r.lines:
                if text.count(rs) == 1 and needs in text:
                    COUNTS[r.id] += 1
                    return text.replace(rs, py)
        elif r.kind == "desc":
            # the first line of a help block: "<command>: <description>"
            head = r.command + ": "
            if text.startswith(head):
                made = text
                ok = True
                # undo each Rust passage (it must be there exactly once); what is left is Python's line
                for py_passage, rs_passage in r.edits:
                    if made.count(rs_passage) != 1:
                        ok = False
                        break
                    made = made.replace(rs_passage, py_passage)
                if ok:
                    COUNTS[r.id] += 1
                    return made
    return text


def fix_output(lines: list[str]) -> list[str]:
    """The daw-rs output lines as Python would print them, as far as the rules go. Output lines of a
    command carry `<n>: `; the lines of a help block share one n."""
    out: list[str] = []
    section: tuple[str, str] | None = None            # (n, "overview" | "help:<command>")
    for i, line in enumerate(lines):
        m = _PREFIX.match(line)
        n, text = (m.group(1), m.group(2)) if m else ("", line)       # one-command runs print no `<n>: `
        if section and (section[0] != n or (not m and not (text.startswith("  ") or text == "examples:"))):
            section = None
        if text.startswith("daw.py <song> <command>"):
            section = (n, "overview")
        else:
            h = re.match(r"^(\w+): ", text)
            if i + 1 < len(lines):
                nm = _PREFIX.match(lines[i + 1])
                nxt = (nm.group(1), nm.group(2)) if nm else ("", lines[i + 1])
                if h and nxt[0] == n and nxt[1].startswith(f"  {h.group(1)} "):
                    section = (n, "help:" + h.group(1))
        where = section[1] if section and section[0] == n else None
        new = _apply(where, text)
        if new is None:
            continue
        out.append(line if new == text else (f"{n}: {new}" if m else new))
    return out


def fix_file_text(text: str) -> str:
    """The text of a song-side file (commands.log) from daw-rs, as Python would write it."""
    rows = []
    for x in text.split("\n"):
        new = _apply(None, x)
        if new is not None:
            rows.append(new)
    return "\n".join(rows)


def rust_only_file(path: str) -> bool:
    """Whether a file only daw-rs has is a known Rust-only file (counted per rule)."""
    for rid, rx in RUST_ONLY_FILES:
        if rx.search(path):
            COUNTS[rid] += 1
            return True
    return False


def summary() -> list[str]:
    rows = ["Rust-only additions skipped (lines):"]
    for r in RULES:
        rows.append(f"  {r.id:<26} {r.command:<8} {COUNTS[r.id]}")
    rows.append("Rust-only files skipped:")
    for rid, _ in RUST_ONLY_FILES:
        rows.append(f"  {rid:<26} {COUNTS[rid]}")
    return rows
