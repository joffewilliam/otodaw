# Effects, eq and sidechain

<!-- test-setup: fx pad add comp -->
<!-- test-setup: fx bass add comp -->
<!-- test-setup: fx bass add ott -->
<!-- test-setup: fx bass add sat -->
<!-- test-setup: fx lead add eq -->

| Command | Example | Does |
|---|---|---|
| `sidechain <tracks...> from <key> [depth=] [release=]` | `sidechain bass from kick depth=6dB` | Ducks tracks or groups when the key track hits. `sidechain <track> off`. |
| `fx <track> key <n\|effect\|instrument> <key track\|off>` | `fx pad key comp kick` | Takes a comp's or gate's key, or a plugin's aux input, from another track. The song still plays that track. Comp and gate keys need a track name of letters, digits, `_`, and `-`. A plugin with no aux input ignores the key, and the render warns. |
| `fx <track> add <effect>` | `fx bass add clip 6dB trim=-3dB` | Adds an effect at the end (`at=1` puts it first). A setting measured in beats (a delay's `time`, a `note`) takes beats (`0.5`, `0.5b`), a note (`1/8`), or a time (`227ms`, `0.227s`) that is turned into beats at the song tempo. |
| `fx <track> set <n\|effect> <values>` | `fx bass set ott depth=50%` | Changes values, keeps the rest. Starting with an effect name replaces it. |
| `fx <track> show <n\|effect\|instrument> [changed] [<words>]` | `fx bass show comp` | Lists the controls of an effect or of the track's instrument: exact name, value, range or choices, and the default when the value differs. Words keep the controls with them in the name or section; `changed` keeps the ones that differ from the preset or the defaults. |
| `fx <track> remove <n\|effect>` | `fx bass remove sat` | Removes an effect. `fx <track>` lists the chain; `fx list` shows every effect and range. |
| `fx <track> bypass <n\|effect>` | `fx bass bypass 2` | Keeps the effect in the chain but the audio passes it by. The chain lists it with `bypass` at the end. `fx <track> enable <n\|effect>` takes the bypass off. |
| `fx <track> move <n\|effect> to <n>` | `fx bass move ott to 1` | Puts an effect at another place in the chain. Automation follows the effect. |
| `eq <track> add <mode> <freq> [<gain>] [q=] [slope=]` | `eq lead add bell 2.5kHz -3dB q=2` | Adds a band to the track's eq, in the first band that is not in use (the eq has 8), and switches it on. Mode: `lowcut`, `highcut`, `bell`, `lowshelf`, `highshelf`, `notch`. A cut has a `slope` of 12, 24, 36 or 48 dB per octave and no gain or Q; a notch has no gain; `slope` is only for cuts. `fx=<n>` names the eq when the track has more than one. Errors: all 8 bands in use, no eq on the track, a value out of range, a gain or Q the type does not have. One undo step. |
| `eq <track> set <band> [mode=] [freq=] [gain=] [q=] [slope=]` | `eq lead set 2 freq=3kHz gain=-4dB` | Changes the values you give on band 1 to 8 and keeps the rest. The band must be in use. |
| `eq <track> on <band>`, `off <band>`, `remove <band>` | `eq lead remove 2` | `on` and `off` switch a band without losing its values; `remove` puts every value of the band back to its default (band 1 is then off). A band is in use when it is on or its mode, freq, gain, q or slope is not the default. |
| `eq <track>` | `eq lead` | Lists the bands in use: `2. bell 2.5kHz -3dB q=2 on`. |
| Band values in `fx` and `automate` | `fx lead set 1 b3_freq=300Hz`, `automate lead b3_gain 1:0dB 4:-6dB fx=1` | Band 1 has the names `mode`, `freq`, `gain`, `q`, `slope`, `on`; bands 2 to 8 repeat them as `b2_mode` to `b8_on`. `freq`, `gain`, `q` and `on` can be automated (the band's `on` fades in and out); `mode` and `slope` cannot. |

The effects that have their own settings are in topic `effect_types`.
