# Automation: lanes and automation clips

| Command | Example | Does |
|---|---|---|
| `automate <track> <param> <bar:value...>` | `automate bass_a cutoff 23:250Hz 24.9:2kHz 25:3kHz` | Draws a lane. `volume` and `pan` are the track's (a pan value here is -1 to 1, not percent); any other name is an effect parameter on the track. `automate <track> <param> off`. `~` after a point shapes the segment to the next point: a curve from -1 to 1 (`9:-10~0.5`; above 0 starts slow, below 0 fast) or `~hold` (the value stays until the next point). The editor's automation lanes send this with the lane's whole point list. |
| `automate clip new <t> <p> <from> <to> [<bar:value> ...] [fx=]` | `automate clip new lead volume 5 9` | A piece of automation to place on the playlist (`docs/model.md`, "Automation clips"). Inside its bars it plays instead of the lane. With points (song bars), a new clip; with no points, the lane's range becomes a clip and the lane keeps its shape on both sides. One undo step for each `automate clip` form. |
| `automate clip move <t> <p> <bar> to <bar> [clip=<index>] [fx=] [track=] [param=] [to_fx=]` | `automate clip move lead volume 5 to 9` | Moves the clip that plays at `<bar>` to a new start. `track=`, `param=`, and `to_fx=` give it another parameter (the values must fit). |
| `automate clip copy <t> <p> <bar> to <bar> [clip=<index>] [fx=] [track=] [param=] [to_fx=]` | `automate clip copy lead volume 5 to 13 track=pad` | The same as `move`, on an independent copy: reuse a clip on another track or parameter. |
| `automate clip trim <t> <p> <bar> to\|from <bar> [clip=<index>] [fx=]` | `automate clip trim lead volume 5 to 7` | Moves the end (`to`) or the start (`from`). The points past the edge stay, so moving it back restores them. |
| `automate clip stretch <t> <p> <bar> to\|from <bar> [clip=<index>] [fx=]` | `automate clip stretch lead volume 5 to 11` | Moves an edge and scales the points with it. |
| `automate clip delete <t> <p> <bar> [clip=<index>] [fx=]` | `automate clip delete lead volume 5` | Removes the clip. |
| `automate clip points <t> <p> <bar> [<position:value> ...] [clip=<index>] [fx=]` | `automate clip points lead volume 5 0:-20 2:-40~0.5 4:-10` | Gives the clip a new point list, as `automate` takes a lane's: positions are bars from the clip's point 0, the numbers in the song file, with the same `~<curve>` and `~hold`. With no points, shows them and the part of them that plays. The clip's bars don't change. |
| `automate clip list [<t>]` | `automate clip list lead` | The clips with their indexes (the `clip=` of the other forms). |

`automate clip new <t> <p> <from> <to>` turns a stretch of a lane into a clip you can `move`, `copy` to another track or parameter, `trim`, `stretch` and `delete`. `automate clip points` rewrites its shape. Use a clip to repeat one filter sweep at each drop.

An eq band's values are automated by name (`b3_gain`; topic `effects`). A parameter of a built-in
instrument takes `fx=instrument`: `automate <t> "<param>" <bar:value> ... fx=instrument`.
