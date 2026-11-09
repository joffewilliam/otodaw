//! Maps a render file to its bars and asks `engine::mix_check` about it, for `done` here and for
//! the `levels` tool in `editor/core`.

use crate::song::Song;
use engine::mix_check::{self, Bars};
use std::path::{Path, PathBuf};

/// The bars a render covers, from the label in its file name (`<song>_all.wav`,
/// `<song>_b1-8.wav` or `<song>_<section>.wav`, as `render` names them). `None` for another file.
pub fn render_bars(song: &Song, name: &str, mix: &Path) -> Option<Bars> {
    let stem = mix.file_stem()?.to_string_lossy().to_string();
    let label = stem.strip_prefix(&format!("{name}_"))?;
    let (first, last) = if label == "all" {
        (1, song.info.bars)
    } else if let Some(sec) = song.info.sections.iter().find(|s| s.name == label) {
        (sec.bars[0], sec.bars[1])
    } else {
        let (a, b) = label.strip_prefix('b')?.split_once('-')?;
        (a.parse().ok()?, b.parse().ok()?)
    };
    if first < 1 || last < first {
        return None;
    }
    let start = song.bar_time(first as f64);
    let starts = (first..=last + 1).map(|b| song.bar_time(b as f64) - start).collect();
    Some(Bars { first, starts })
}

/// The line `done` adds when the last render has problems. It never stops the turn.
pub fn done_line(song: &Song, name: &str, renders: &[PathBuf]) -> Option<String> {
    let (mix, stems) = mix_check::last_render(renders)?;
    let bars = render_bars(song, name, &mix);
    let problems = mix_check::check_file(&mix, stems.as_deref(), bars.as_ref()).ok()?;
    mix_check::done_line(&problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Song {
        let text = "[song]\nname = \"t\"\nbpm = 120.0\nbars = 32\nsections = [ { name = \"drop\", bars = [9, 16] } ]\n";
        Song::loads(text, None).unwrap_or_else(|e| panic!("{e:?}"))
    }

    #[test]
    fn a_range_a_section_and_all_give_their_bars() {
        let s = song();
        let bars = render_bars(&s, "t", Path::new("x/t_b5-8.wav")).unwrap();
        assert_eq!(bars.first, 5);
        assert_eq!(bars.starts.len(), 5);
        assert!((bars.starts[1] - 2.0).abs() < 1e-9, "{bars:?}");
        assert_eq!(render_bars(&s, "t", Path::new("t_drop.wav")).unwrap().first, 9);
        let all = render_bars(&s, "t", Path::new("t_all.wav")).unwrap();
        assert_eq!((all.first, all.starts.len()), (1, 33));
        assert_eq!(render_bars(&s, "t", Path::new("other.wav")), None);
        assert_eq!(render_bars(&s, "t", Path::new("t_nothing.wav")), None);
    }
}
