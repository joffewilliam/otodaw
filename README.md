# Music

Royalty-free background music made by code: a model writes a short song plan, and the framework
turns it into a song with real synths, samples and plugins. Every sound comes from a plugin, a
sample or a synth patch, never from an audio-generating model.

Status: proof of concept. It stays local. Licences of plugins and samples are not checked yet;
the code and assets get a full licence review and rebuild before anything is hosted.

| Folder | What it is |
|---|---|
| `tools/music/` | The render pipeline: songs as code, Surge XT / sfizz / sampler rendering, mixing, checks. See `docs/music_pipeline.md`. |
| `docs/music_research/` | Genre research: family tree, one file per subgenre, measured reference tracks. |
| `docs/framework.md` | The framework design: song plan, part writers, sound design, checks. |

Moved out of the Paperwing repo on 2026-11-05 with its history (branch music/genre-research).
Paperwing still has its own copy of `tools/music` until it switches to this repo.

Large downloads (plugins, sample libraries, the Python venv) stay in `D:\New folder\tools\music`.
