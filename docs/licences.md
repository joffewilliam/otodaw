# Licences

Every third-party part the Windows installer ships, from `python editor/tools/licences.py`.
Run it again after a dependency change; it also writes `docs/licences.txt`, the full texts
that the installer bundles and Help > Licences shows. A licence that isn't MIT, Apache 2.0, BSD, zlib, ISC,
MPL 2.0, Unicode, Unlicense, CC0, 0BSD or Boost is marked **check**.

## Needs a decision before sale

| Part | Version | Licence |
|---|---|---|
| libgit2 (C library in `libgit2-sys`) | 1.9 | GPL-2.0 WITH GCC-exception-2.0 **check**: the linking exception allows a closed app; its COPYING file ships in docs/licences.txt |

C libraries compiled in by `-sys` crates (the crate licence above covers only the Rust side):

| Crate | C library | Licence |
|---|---|---|
| libgit2-sys | libgit2 | GPL-2.0 WITH GCC-exception-2.0 |
| libz-sys | zlib | Zlib |
| aotuv_lancer_vorbis_sys | libvorbis (aoTuV) | BSD-3-Clause |
| ogg_next_sys | libogg | BSD-3-Clause |

Outside the code, also before sale:

- **Surge XT** (GPL 3) and **sfizz** (BSD 2-Clause) are not shipped. The app finds Surge XT in
  the plugin folders or `<tools>\surge-xt`, and sfizz in the plugin folders. Rendering
  their output is fine; shipping Surge XT inside the installer would bring GPL 3 terms.
- **Sample libraries** are not shipped. Several forbid redistribution; their terms are in
  `tools/music/CREDITS.md` and `tools/music/assets.lock.json` (both shipped, for the
  browser's licence column). The recorded instruments below are shipped: they are built only
  from libraries that allow it.
- **WebView2** is Microsoft's runtime, already part of Windows 11; the installer downloads
  its bootstrapper only when it's missing.
- The **Visual C++ runtime** is linked into both exes (`editor/.cargo/config.toml`,
  `+crt-static`), so a clean PC needs no redistributable.

## Recorded instruments

The 90 instruments in `instruments/` are shipped. `tools/music/build_instruments.py` builds
them from the recipes in `instruments_src/`, only from recordings that may be redistributed and
sold: CC0, the Unlicense, CC BY 4.0 and MIT. `docs/licences.txt` lists each one's credit and prints the notices
that CC BY 4.0 and MIT ask for (`instruments_src/notices/`).

| Instrument | Source | Licence | Credit |
|---|---|---|---|
| 1970s drum kit | gogodze_phu_2 | CC0-1.0 | Gogodze Phu Vol II (Karoryfer Samples) |
| Accordion | freepats_accordion | CC0-1.0 | FreePats Button Accordion HN; a Hohner accordion recorded by Jeff Stauffer, sound bank by michael02022 |
| Alto recorder | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Alto sax | weresax | CC0-1.0 | Weresax (Karoryfer Samples) |
| Analog drum machine kit | mck_drum_machines | CC0-1.0 | MckSamplePacks, MckAudio; one-shots of a Behringer RD-6 |
| Bagpipe | freepats_bagpipe | CC0-1.0 | FreePats Bagpipe; recorded by Gilles Sadowski on a bagpipe in G designed by Rémy Dubois and built by Olle Geris |
| Balafon | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Banjo | ganjo | CC0-1.0 | Ganjo; an SX six-string banjo recorded, edited and mapped by itsclipping |
| Baritone sax | bear_sax | CC0-1.0 | Bear Sax (Karoryfer Samples); a 1926 Conn baritone saxophone |
| Bass recorder | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Bassoon | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Bowed psaltery | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Bowed vibraphone | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Brass section | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Brush kit | swirly_drums | CC0-1.0 | Swirly Drums (Karoryfer Samples) |
| Cello | bigcat_cello | CC0-1.0 | Karoryfer x bigcat cello (Karoryfer Samples); cello performed by Kamila Borowiak |
| Cellos | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Choir aah | epic_choir | CC-BY-4.0 | Choir samples derived from VocalSet (Wilkins, Seetharaman, Wahl, Pardo 2018), CC BY 4.0, https://doi.org/10.5281/zenodo.1442513 - epic-choir by thepok; changes: sections mixed across the range, re-pitched, trimmed, levelled and converted to FLAC for otodaw |
| Choir ooh | epic_choir | CC-BY-4.0 | Choir samples derived from VocalSet (Wilkins, Seetharaman, Wahl, Pardo 2018), CC BY 4.0, https://doi.org/10.5281/zenodo.1442513 - epic-choir by thepok; changes: sections mixed across the range, re-pitched, trimmed, levelled and converted to FLAC for otodaw |
| Church organ | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Clarinet | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Clean electric guitar | emilyguitar | CC0-1.0 | Emilyguitar (Karoryfer Samples); an Epiphone Emily the Strange guitar played and mapped by D. Smolken |
| Dan tranh | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Double bass bowed | meatbass | CC0-1.0 | Meatbass (Karoryfer Samples); a 1958 Otto Rubner double bass played and mapped by Drogomir Smolken, recorded by Ludwik Zamenhof |
| Double bass plucked | meatbass | CC0-1.0 | Meatbass (Karoryfer Samples); a 1958 Otto Rubner double bass played and mapped by Drogomir Smolken, recorded by Ludwik Zamenhof |
| Drawbar organ | freepats_organ | CC0-1.0 | FreePats Drawbar Organ Emulation; recorded from the setBfree organ by Roberto, zenvoid.org |
| Drum kit | VCSL, big_rusty_drums | CC0-1.0 | Big Rusty Drums (Karoryfer Samples); hand percussion from the Versilian Community Sample Library, Versilian Studios LLC |
| Drum machine kit | mck_drum_machines | CC0-1.0 | MckSamplePacks, MckAudio; one-shots of a Roland TR-8 (808 and 727 sounds, a 909 ride, a 707 tambourine) |
| Electric bass finger | fashionbass | CC0-1.0 | Fashionbass (Karoryfer Samples); a Killer KB-Simmony bass guitar played and mapped by D. Smolken |
| Electric bass pick | black_and_blue_basses | CC0-1.0 | Black And Blue Basses (Karoryfer Samples); the baby blue bass, played with a pick on the bridge pickup |
| Electric piano | discordgm_rhodes | CC0-1.0 | jRhodes3c, General MIDI version; a 1977 Rhodes Mark I recorded by Jeff Learman |
| Erhu | aliexpress_erhu | CC0-1.0 | Aliexpress Erhu (sfzinstruments) |
| FM clavinet | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| FM electric piano | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| FM piano | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Flatwound bass | swagbass | CC0-1.0 | Swagbass (Karoryfer Samples); a bass guitar with flatwound strings played and mapped by D. Smolken |
| Flute | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Folk harp | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| French horn | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Glockenspiel | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Grand piano | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Guitar harmonics | bjam | MIT | Blue Jeans and Moonbeams (BJAM 5) by Malaclypse the Younger, MIT License; samples trimmed, levelled and converted to FLAC for otodaw |
| Hand chimes | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Hand drums kit | VCSL, gogodze_phu_1 | CC0-1.0 | Gogodze Phu Vol I (Karoryfer Samples): bobobo drums and cajon; bongos, congas, darbuka and frame drums from the Versilian Community Sample Library, Versilian Studios LLC |
| Harmon mute trumpet | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Harmonica | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Harp | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Harpsichord | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Hollowbody bass | big_little_bass | CC0-1.0 | Big Little Bass (Karoryfer Samples); a Washburn AB95 hollowbody bass guitar |
| Jazz guitar | fsbs_jazz | CC0-1.0 | FreePats Electric Guitar FSBS (jazz); a Fender electric guitar sampled direct and processed through an amplifier and effects rack by the FreePats project |
| Kalimba | freepats_kalimba | CC0-1.0 | FreePats Kalimba; recorded by Xavimart, Gonzalo and Roberto, zenvoid.org |
| Male voice | legato_vocal_tutorial | CC0-1.0 | Legato vocal tutorial; the voice of Karoryfer Hadzi-Fia, Karoryfer Samples |
| Marimba | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Muted French horn | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Muted guitar | bjam | MIT | Blue Jeans and Moonbeams (BJAM 5) by Malaclypse the Younger, MIT License; samples trimmed, levelled and converted to FLAC for otodaw |
| Muted trumpet | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Nylon guitar | spanish_classical_guitar | CC0-1.0 | FreePats Spanish Classical Guitar; recorded and edited by Roberto for the FreePats project |
| Oboe | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Ocarina | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Orchestral percussion kit | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Pan flute | party_pipes | MIT | Party Pipes (Singing Straws) by Malaclypse the Younger, MIT License; samples trimmed, levelled and converted to FLAC for otodaw |
| Percussive organ | freepats_organ | CC0-1.0 | FreePats Percussive Organ Emulation; recorded from the setBfree organ by the Strix SoundFont Team |
| Piccolo | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Pizzicato strings | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Plucked psaltery | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Renaissance organ | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Rock organ | freepats_organ | CC0-1.0 | FreePats Rock Organ Emulation; recorded from the setBfree organ by the Strix SoundFont Team |
| Soprano recorder | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Soprano sax | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Steel drums | jsteeldrum | Unlicense | jSteelDrum; a hand-made Trinidad steel drum recorded by Jeff Learman |
| Steel-string guitar | shinyguitar | CC0-1.0 | Shinyguitar (Karoryfer Samples); an archtop guitar played and mapped by D. Smolken, microphone signal |
| String section | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Strumstick | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Tenor recorder | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Tenor sax | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Timpani | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Tremolo strings | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Trombone | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Trumpet | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Tuba | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Tubular bells | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Tubular glockenspiel | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Ukulele | ukulele | CC0-1.0 | FreePats Ukulele; a Flight Fireball tenor ukulele recorded by Mateusz Dąbrowski |
| Upright piano | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Vibraphone | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Violas | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Violin | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Violins | VSCO-2-CE | CC0-1.0 | VS Chamber Orchestra: Community Edition, recorded by Sam Gossner & Simon Dalzell, sample cutting by Elan Hickler/Soundemote |
| Wine glasses | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |
| Xylophone | VCSL | CC0-1.0 | Versilian Community Sample Library, Versilian Studios LLC |

## Plugin host and vendored code

| Part | Where | Licence |
|---|---|---|
| music-plughost.exe | `editor/plughost` (this project) | ours |
| Signalsmith Stretch | `editor/engine/vendor/signalsmith/signalsmith-stretch` | MIT |
| Signalsmith Linear | `editor/engine/vendor/signalsmith/signalsmith-linear` | MIT |

## npm packages bundled into the page (3)

| Package | Version | Licence |
|---|---|---|
| @tauri-apps/api | 2.12.4 | Apache-2.0 OR MIT |
| @xterm/addon-fit | 0.11.0 | MIT |
| @xterm/xterm | 6.0.0 | MIT |

## Rust crates (318)

Normal dependencies of `music-editor` and `music-plughost` for `x86_64-pc-windows-msvc`;
build tools and dev dependencies aren't shipped and aren't listed.

| Crate | Version | Licence |
|---|---|---|
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 |
| agent-client-protocol | 5.0.0 | Apache-2.0 |
| agent-client-protocol-schema | 1.15.1 | Apache-2.0 |
| aho-corasick | 1.1.5 | Unlicense OR MIT |
| alloc-no-stdlib | 3.0.0 | BSD-3-Clause |
| alloc-stdlib | 0.3.0 | BSD-3-Clause |
| anyhow | 1.0.104 | MIT OR Apache-2.0 |
| aotuv_lancer_vorbis_sys | 0.1.6 | BSD-3-Clause |
| atomic-waker | 1.1.2 | Apache-2.0 OR MIT |
| axum | 0.8.9 | MIT |
| axum-core | 0.5.6 | MIT |
| base64 | 0.23.1 | MIT OR Apache-2.0 |
| bit-set | 0.8.0 | Apache-2.0 OR MIT |
| bit-vec | 0.8.0 | Apache-2.0 OR MIT |
| bitflags | 1.3.2 | MIT/Apache-2.0 |
| bitflags | 2.13.2 | MIT OR Apache-2.0 |
| blake2 | 0.10.6 | MIT OR Apache-2.0 |
| block-buffer | 0.10.4 | MIT OR Apache-2.0 |
| block-buffer | 0.12.1 | MIT OR Apache-2.0 |
| brotli | 9.1.1 | BSD-3-Clause AND MIT |
| brotli-decompressor | 6.2.0 | BSD-3-Clause/MIT |
| bytemuck | 1.25.2 | Zlib OR Apache-2.0 OR MIT |
| byteorder | 1.5.0 | Unlicense OR MIT |
| bytes | 1.12.1 | MIT |
| cfb | 0.14.0 | MIT |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 |
| chacha20 | 0.10.2 | MIT OR Apache-2.0 |
| chrono | 0.4.45 | MIT OR Apache-2.0 |
| clack-common | 0.2.0 | MIT OR Apache-2.0 |
| clack-extensions | 0.2.0 | MIT OR Apache-2.0 |
| clack-host | 0.2.0 | MIT OR Apache-2.0 |
| clap-sys | 0.5.0 | MIT/Apache-2.0 |
| claxon | 0.4.3 | Apache-2.0 |
| com-scrape-types | 0.1.1 | MIT OR Apache-2.0 |
| const-oid | 0.10.2 | Apache-2.0 OR MIT |
| constant_time_eq | 0.6.1 | CC0-1.0 OR MIT-0 OR Apache-2.0 |
| cookie | 0.18.2 | MIT OR Apache-2.0 |
| cpal | 0.15.3 | Apache-2.0 |
| cpufeatures | 0.2.17 | MIT OR Apache-2.0 |
| cpufeatures | 0.3.1 | MIT OR Apache-2.0 |
| crc | 3.4.0 | MIT OR Apache-2.0 |
| crc-catalog | 2.5.0 | MIT OR Apache-2.0 |
| crc32fast | 1.5.4 | MIT OR Apache-2.0 |
| crossbeam-channel | 0.5.17 | MIT OR Apache-2.0 |
| crossbeam-utils | 0.8.23 | MIT OR Apache-2.0 |
| crypto-common | 0.1.7 | MIT OR Apache-2.0 |
| crypto-common | 0.2.2 | MIT OR Apache-2.0 |
| ctor | 1.0.13 | Apache-2.0 OR MIT |
| dasp_sample | 0.11.0 | MIT OR Apache-2.0 |
| deflate64 | 0.1.12 | MIT |
| deranged | 0.5.9 | MIT OR Apache-2.0 |
| derive_more | 2.1.1 | MIT |
| digest | 0.10.7 | MIT OR Apache-2.0 |
| digest | 0.11.3 | MIT OR Apache-2.0 |
| dirs | 7.0.0 | MIT OR Apache-2.0 |
| dirs-sys | 0.5.0 | MIT OR Apache-2.0 |
| downcast-rs | 1.2.1 | MIT/Apache-2.0 |
| dpi | 0.1.2 | Apache-2.0 AND MIT |
| dunce | 1.0.5 | CC0-1.0 OR MIT-0 OR Apache-2.0 |
| dyn-clone | 1.0.20 | MIT OR Apache-2.0 |
| equivalent | 1.0.3 | Apache-2.0 OR MIT |
| erased-serde | 0.4.11 | MIT OR Apache-2.0 |
| errno | 0.3.14 | MIT OR Apache-2.0 |
| extended | 0.1.0 | MIT |
| fancy-regex | 0.20.0 | MIT |
| fastrand | 2.5.0 | Apache-2.0 OR MIT |
| filedescriptor | 0.8.3 | MIT |
| fixedbitset | 0.5.7 | MIT OR Apache-2.0 |
| flacenc | 0.5.1 | Apache-2.0 |
| flate2 | 1.1.10 | MIT OR Apache-2.0 |
| fnv | 1.0.7 | Apache-2.0 / MIT |
| foldhash | 0.2.0 | Zlib |
| form_urlencoded | 1.2.2 | MIT OR Apache-2.0 |
| futures | 0.3.34 | MIT OR Apache-2.0 |
| futures-channel | 0.3.34 | MIT OR Apache-2.0 |
| futures-concurrency | 7.7.1 | MIT OR Apache-2.0 |
| futures-core | 0.3.34 | MIT OR Apache-2.0 |
| futures-executor | 0.3.34 | MIT OR Apache-2.0 |
| futures-io | 0.3.34 | MIT OR Apache-2.0 |
| futures-lite | 2.6.1 | Apache-2.0 OR MIT |
| futures-sink | 0.3.34 | MIT OR Apache-2.0 |
| futures-task | 0.3.34 | MIT OR Apache-2.0 |
| futures-util | 0.3.34 | MIT OR Apache-2.0 |
| generic-array | 0.14.7 | MIT |
| getrandom | 0.2.17 | MIT OR Apache-2.0 |
| getrandom | 0.3.4 | MIT OR Apache-2.0 |
| getrandom | 0.4.3 | MIT OR Apache-2.0 |
| git2 | 0.20.4 | MIT OR Apache-2.0 |
| glob | 0.3.4 | MIT OR Apache-2.0 |
| hash32 | 0.3.1 | MIT OR Apache-2.0 |
| hashbrown | 0.17.1 | MIT OR Apache-2.0 |
| heapless | 0.8.0 | MIT OR Apache-2.0 |
| heck | 0.5.0 | MIT OR Apache-2.0 |
| hound | 3.5.1 | Apache-2.0 |
| http | 1.5.0 | MIT OR Apache-2.0 |
| http-body | 1.1.0 | MIT |
| http-body-util | 0.1.5 | MIT |
| httparse | 1.10.1 | MIT OR Apache-2.0 |
| httpdate | 1.0.3 | MIT OR Apache-2.0 |
| hybrid-array | 0.4.15 | MIT OR Apache-2.0 |
| hyper | 1.12.0 | MIT |
| hyper-rustls | 0.27.10 | Apache-2.0 OR ISC OR MIT |
| hyper-util | 0.1.21 | MIT |
| icu_collections | 2.4.0 | Unicode-3.0 |
| icu_locale_core | 2.4.0 | Unicode-3.0 |
| icu_normalizer | 2.4.0 | Unicode-3.0 |
| icu_normalizer_data | 2.4.0 | Unicode-3.0 |
| icu_properties | 2.4.0 | Unicode-3.0 |
| icu_properties_data | 2.4.0 | Unicode-3.0 |
| icu_provider | 2.4.0 | Unicode-3.0 |
| idna | 1.1.0 | MIT OR Apache-2.0 |
| idna_adapter | 1.2.2 | Apache-2.0 OR MIT |
| indexmap | 2.14.2 | Apache-2.0 OR MIT |
| infer | 0.22.0 | MIT |
| ipnet | 2.12.2 | MIT OR Apache-2.0 |
| itoa | 1.0.18 | MIT OR Apache-2.0 |
| json-patch | 4.2.0 | MIT/Apache-2.0 |
| jsonptr | 0.7.1 | MIT OR Apache-2.0 |
| keyboard-types | 0.8.3 | MIT OR Apache-2.0 |
| keyring | 3.6.3 | MIT OR Apache-2.0 |
| lazy_static | 1.5.1 | MIT OR Apache-2.0 |
| libc | 0.2.191 | MIT OR Apache-2.0 |
| libgit2-sys | 0.18.8+1.9.7 | MIT OR Apache-2.0 |
| libloading | 0.8.9 | ISC |
| libz-sys | 1.1.31 | MIT OR Apache-2.0 |
| litemap | 0.8.3 | Unicode-3.0 |
| lock_api | 0.4.14 | MIT OR Apache-2.0 |
| log | 0.4.35 | MIT OR Apache-2.0 |
| matchit | 0.8.4 | MIT AND BSD-3-Clause |
| md-5 | 0.10.6 | MIT OR Apache-2.0 |
| memchr | 2.8.3 | Unlicense OR MIT |
| memmap2 | 0.9.12 | MIT OR Apache-2.0 |
| midir | 0.10.4 | MIT |
| mime | 0.3.18 | MIT OR Apache-2.0 |
| minisign-verify | 0.3.0 | MIT |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 |
| mio | 1.2.4 | MIT |
| muda | 0.20.0 | Apache-2.0 OR MIT |
| nanomp3 | 0.2.0 | MIT OR Apache-2.0 |
| nanomp3-core | 0.2.0 | MIT OR Apache-2.0 |
| nix | 0.28.0 | MIT |
| notify | 8.2.1 | CC0-1.0 |
| notify-types | 2.2.0 | MIT OR Apache-2.0 |
| num-complex | 0.4.6 | MIT OR Apache-2.0 |
| num-conv | 0.2.2 | MIT OR Apache-2.0 |
| num-integer | 0.1.47 | MIT OR Apache-2.0 |
| num-traits | 0.2.19 | MIT OR Apache-2.0 |
| ogg_next_sys | 0.1.5 | BSD-3-Clause |
| once_cell | 1.21.4 | MIT OR Apache-2.0 |
| option-ext | 0.2.0 | MPL-2.0 |
| parking | 2.2.1 | Apache-2.0 OR MIT |
| parking_lot | 0.12.5 | MIT OR Apache-2.0 |
| parking_lot_core | 0.9.12 | MIT OR Apache-2.0 |
| percent-encoding | 2.3.2 | MIT OR Apache-2.0 |
| phf | 0.13.1 | MIT |
| phf_shared | 0.13.1 | MIT |
| pin-project | 1.1.13 | Apache-2.0 OR MIT |
| pin-project-lite | 0.2.17 | Apache-2.0 OR MIT |
| plist | 1.10.3 | MIT |
| portable-pty | 0.9.0 | MIT |
| potential_utf | 0.1.6 | Unicode-3.0 |
| powerfmt | 0.2.1 | MIT OR Apache-2.0 |
| primal-check | 0.3.4 | MIT OR Apache-2.0 |
| quick-xml | 0.42.0 | MIT |
| rand | 0.10.3 | MIT OR Apache-2.0 |
| rand_core | 0.10.1 | MIT OR Apache-2.0 |
| raw-window-handle | 0.6.2 | MIT OR Apache-2.0 OR Zlib |
| ref-cast | 1.0.27 | MIT OR Apache-2.0 |
| regex | 1.13.1 | MIT OR Apache-2.0 |
| regex-automata | 0.4.18 | MIT OR Apache-2.0 |
| regex-lite | 0.1.9 | MIT OR Apache-2.0 |
| regex-syntax | 0.8.11 | MIT OR Apache-2.0 |
| reqwest | 0.13.5 | MIT OR Apache-2.0 |
| rfd | 0.17.2 | MIT |
| ring | 0.17.14 | Apache-2.0 AND ISC |
| rmcp | 3.9.0 | Apache-2.0 |
| rtrb | 0.3.6 | MIT OR Apache-2.0 |
| rustc-hash | 2.1.3 | Apache-2.0 OR MIT |
| rustfft | 6.4.1 | MIT OR Apache-2.0 |
| rustls | 0.23.46 | Apache-2.0 OR ISC OR MIT |
| rustls-pki-types | 1.15.1 | MIT OR Apache-2.0 |
| rustls-platform-verifier | 0.7.1 | MIT OR Apache-2.0 |
| rustls-webpki | 0.103.16 | ISC |
| rusty_mp3 | 1.0.5 | Apache-2.0 |
| safe_arch | 1.2.0 | Zlib OR Apache-2.0 OR MIT |
| same-file | 1.0.6 | Unlicense/MIT |
| schemars | 1.2.3 | MIT |
| scopeguard | 1.2.0 | MIT OR Apache-2.0 |
| semver | 1.0.28 | MIT OR Apache-2.0 |
| serde | 1.0.229 | MIT OR Apache-2.0 |
| serde-untagged | 0.1.9 | MIT OR Apache-2.0 |
| serde_core | 1.0.229 | MIT OR Apache-2.0 |
| serde_json | 1.0.154 | MIT OR Apache-2.0 |
| serde_spanned | 0.6.9 | MIT OR Apache-2.0 |
| serde_spanned | 1.1.2 | MIT OR Apache-2.0 |
| serde_with | 3.24.0 | MIT OR Apache-2.0 |
| serial2 | 0.2.39 | BSD-2-Clause OR Apache-2.0 |
| serialize-to-javascript | 0.1.2 | MIT OR Apache-2.0 |
| sha1 | 0.10.7 | MIT OR Apache-2.0 |
| sha2 | 0.10.9 | MIT OR Apache-2.0 |
| sha2 | 0.11.1 | MIT OR Apache-2.0 |
| shared_library | 0.1.9 | Apache-2.0/MIT |
| shell-words | 1.1.1 | MIT/Apache-2.0 |
| simd-adler32 | 0.3.10 | MIT |
| siphasher | 1.0.4 | MIT OR Apache-2.0 |
| slab | 0.4.12 | MIT |
| smallvec | 1.16.4 | MIT OR Apache-2.0 |
| socket2 | 0.6.5 | MIT OR Apache-2.0 |
| softbuffer | 0.4.8 | MIT OR Apache-2.0 |
| sse-stream | 0.2.6 | MIT OR Apache-2.0 |
| stable_deref_trait | 1.2.1 | MIT OR Apache-2.0 |
| strength_reduce | 0.2.4 | MIT OR Apache-2.0 |
| strum | 0.28.0 | MIT |
| subtle | 2.6.1 | BSD-3-Clause |
| symphonia | 0.6.1 | MPL-2.0 |
| symphonia-bundle-flac | 0.6.1 | MPL-2.0 |
| symphonia-bundle-mp3 | 0.6.1 | MPL-2.0 |
| symphonia-codec-pcm | 0.6.1 | MPL-2.0 |
| symphonia-codec-vorbis | 0.6.1 | MPL-2.0 |
| symphonia-common | 0.6.1 | MPL-2.0 |
| symphonia-core | 0.6.1 | MPL-2.0 |
| symphonia-format-ogg | 0.6.1 | MPL-2.0 |
| symphonia-format-riff | 0.6.1 | MPL-2.0 |
| symphonia-metadata | 0.6.1 | MPL-2.0 |
| sync_wrapper | 1.0.2 | Apache-2.0 |
| tao | 0.37.2 | Apache-2.0 |
| tauri | 2.12.5 | Apache-2.0 OR MIT |
| tauri-plugin-dialog | 2.8.4 | Apache-2.0 OR MIT |
| tauri-plugin-fs | 2.7.1 | Apache-2.0 OR MIT |
| tauri-plugin-updater | 2.14.1 | Apache-2.0 OR MIT |
| tauri-runtime | 2.12.2 | Apache-2.0 OR MIT |
| tauri-runtime-wry | 2.12.3 | Apache-2.0 OR MIT |
| tauri-utils | 2.10.2 | Apache-2.0 OR MIT |
| tempfile | 3.27.0 | MIT OR Apache-2.0 |
| thiserror | 1.0.69 | MIT OR Apache-2.0 |
| thiserror | 2.0.21 | MIT OR Apache-2.0 |
| time | 0.3.55 | MIT OR Apache-2.0 |
| time-core | 0.1.9 | MIT OR Apache-2.0 |
| tinystr | 0.8.5 | Unicode-3.0 |
| tinyvec | 1.13.3 | Zlib OR Apache-2.0 OR MIT |
| tokio | 1.54.1 | MIT |
| tokio-rustls | 0.26.6 | MIT OR Apache-2.0 |
| tokio-stream | 0.1.19 | MIT |
| tokio-util | 0.7.20 | MIT |
| toml | 0.8.23 | MIT OR Apache-2.0 |
| toml | 0.9.12+spec-1.1.0 | MIT OR Apache-2.0 |
| toml | 1.2.0+spec-1.1.0 | MIT OR Apache-2.0 |
| toml_datetime | 0.6.11 | MIT OR Apache-2.0 |
| toml_datetime | 0.7.5+spec-1.1.0 | MIT OR Apache-2.0 |
| toml_datetime | 1.1.2+spec-1.1.0 | MIT OR Apache-2.0 |
| toml_edit | 0.22.27 | MIT OR Apache-2.0 |
| toml_parser | 1.1.5+spec-1.1.0 | MIT OR Apache-2.0 |
| toml_write | 0.1.2 | MIT OR Apache-2.0 |
| toml_writer | 1.2.0+spec-1.1.0 | MIT OR Apache-2.0 |
| tower | 0.5.3 | MIT |
| tower-http | 0.6.11 | MIT |
| tower-layer | 0.3.3 | MIT |
| tower-service | 0.3.3 | MIT |
| tracing | 0.1.44 | MIT |
| tracing-core | 0.1.36 | MIT |
| transpose | 0.2.3 | MIT OR Apache-2.0 |
| try-lock | 0.2.5 | MIT |
| typed-path | 0.13.0 | MIT OR Apache-2.0 |
| typeid | 1.0.3 | MIT OR Apache-2.0 |
| typenum | 1.20.1 | MIT OR Apache-2.0 |
| unicode-normalization | 0.1.26 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| unicode-segmentation | 1.13.3 | MIT OR Apache-2.0 |
| untrusted | 0.9.0 | ISC |
| url | 2.5.8 | MIT OR Apache-2.0 |
| urlpattern | 0.6.0 | MIT |
| utf8_iter | 1.1.0 | Apache-2.0 OR MIT |
| utf_types | 1.0.0 | Apache-2.0 OR MIT |
| uuid | 1.29.0 | Apache-2.0 OR MIT |
| vorbis_rs | 0.5.6 | BSD-3-Clause |
| vst3 | 0.3.0 | MIT OR Apache-2.0 |
| walkdir | 2.5.0 | Unlicense/MIT |
| want | 0.3.2 | MIT |
| web-time | 1.1.0 | MIT OR Apache-2.0 |
| webview2-com | 0.39.1 | MIT |
| webview2-com-sys | 0.39.1 | MIT |
| wide | 1.7.1 | Zlib OR Apache-2.0 OR MIT |
| winapi | 0.3.9 | MIT/Apache-2.0 |
| winapi-util | 0.1.11 | Unlicense OR MIT |
| window-vibrancy | 0.8.1 | Apache-2.0 OR MIT |
| windows | 0.54.0 | MIT OR Apache-2.0 |
| windows | 0.56.0 | MIT OR Apache-2.0 |
| windows | 0.62.2 | MIT OR Apache-2.0 |
| windows-collections | 0.3.2 | MIT OR Apache-2.0 |
| windows-core | 0.54.0 | MIT OR Apache-2.0 |
| windows-core | 0.56.0 | MIT OR Apache-2.0 |
| windows-core | 0.62.2 | MIT OR Apache-2.0 |
| windows-future | 0.3.2 | MIT OR Apache-2.0 |
| windows-link | 0.2.1 | MIT OR Apache-2.0 |
| windows-numerics | 0.3.1 | MIT OR Apache-2.0 |
| windows-registry | 0.6.1 | MIT OR Apache-2.0 |
| windows-result | 0.1.2 | MIT OR Apache-2.0 |
| windows-result | 0.4.1 | MIT OR Apache-2.0 |
| windows-strings | 0.5.1 | MIT OR Apache-2.0 |
| windows-sys | 0.60.2 | MIT OR Apache-2.0 |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 |
| windows-targets | 0.52.6 | MIT OR Apache-2.0 |
| windows-targets | 0.53.5 | MIT OR Apache-2.0 |
| windows-threading | 0.2.1 | MIT OR Apache-2.0 |
| windows-version | 0.1.7 | MIT OR Apache-2.0 |
| windows_x86_64_msvc | 0.52.6 | MIT OR Apache-2.0 |
| windows_x86_64_msvc | 0.53.1 | MIT OR Apache-2.0 |
| winnow | 0.7.15 | MIT |
| winnow | 1.0.5 | MIT |
| winreg | 0.10.1 | MIT |
| writeable | 0.6.4 | Unicode-3.0 |
| wry | 0.57.1 | Apache-2.0 OR MIT |
| yoke | 0.8.4 | Unicode-3.0 |
| zerofrom | 0.1.8 | Unicode-3.0 |
| zeroize | 1.9.1 | Apache-2.0 OR MIT |
| zerotrie | 0.2.5 | Unicode-3.0 |
| zerovec | 0.11.9 | Unicode-3.0 |
| zip | 9.4.2 | MIT |
| zmij | 1.0.23 | MIT |
