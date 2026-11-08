//! Sizes for a plugin's editor: the pure arithmetic behind asking a resizable editor for a size
//! that fits the monitor (host/vst3.rs, host/clap.rs).

/// How many sizes to ask a plugin about before giving up.
const TRIES: u32 = 10;

/// `(w, h)` made as small as it needs to be to fit inside `max`, keeping its shape. Never bigger
/// than it was and never 0 in a dimension.
pub fn shrink_to_fit((w, h): (u32, u32), (max_w, max_h): (u32, u32)) -> (u32, u32) {
    if w == 0 || h == 0 || (w <= max_w && h <= max_h) {
        return (w, h);
    }
    // whole-number arithmetic so the tight side comes out exactly at its limit
    let (w, h, mw, mh) = (w as u64, h as u64, max_w as u64, max_h as u64);
    let (nw, nh) = if mw * h <= mh * w { (mw, h * mw / w) } else { (w * mh / h, mh) };
    ((nw as u32).max(1), (nh as u32).max(1))
}

/// The size to ask a resizable editor for so that it fits inside `max`. `check` gives the size the
/// plugin would really take for a wanted size (VST3 `checkSizeConstraint`, CLAP `adjust_size`) or
/// None when it refuses. A plugin can round a size up to its own steps, so each answer that is
/// still too big is asked about again with a smaller limit. None: nothing inside `max` was found.
pub fn fitting_size(current: (u32, u32), max: (u32, u32), mut check: impl FnMut(u32, u32) -> Option<(u32, u32)>) -> Option<(u32, u32)> {
    let mut limit = max;
    for _ in 0..TRIES {
        let want = shrink_to_fit(current, limit);
        let got = check(want.0, want.1)?;
        if got.0 == 0 || got.1 == 0 {
            return None;
        }
        if got.0 <= max.0 && got.1 <= max.1 {
            return Some(got);
        }
        // still too big: ask again with a limit 4% smaller
        limit = ((limit.0 - limit.0 / 25).max(1), (limit.1 - limit.1 / 25).max(1));
    }
    None
}

/// Resizes an editor to fit inside `max` and returns the size it really has. `apply` sets a size
/// and gives back the editor's size afterwards (a plugin can round again once it has taken the
/// size), so a result that is still too big is asked for again with a smaller limit.
pub fn resize_to_fit(
    current: (u32, u32),
    max: (u32, u32),
    mut check: impl FnMut(u32, u32) -> Option<(u32, u32)>,
    mut apply: impl FnMut(u32, u32) -> (u32, u32),
) -> (u32, u32) {
    let mut limit = max;
    let mut now = current;
    for _ in 0..4 {
        let Some(want) = fitting_size(now, limit, &mut check) else { return now };
        now = apply(want.0, want.1);
        if now.0 <= max.0 && now.1 <= max.1 {
            return now;
        }
        limit = ((limit.0 - limit.0 / 25).max(1), (limit.1 - limit.1 / 25).max(1));
    }
    now
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_that_fits_stays() {
        assert_eq!(shrink_to_fit((800, 600), (800, 600)), (800, 600));
        assert_eq!(shrink_to_fit((400, 300), (2000, 2000)), (400, 300));
    }

    #[test]
    fn a_size_shrinks_to_its_tightest_side_and_keeps_its_shape() {
        assert_eq!(shrink_to_fit((2396, 1493), (2500, 1300)), (2086, 1300));
        assert_eq!(shrink_to_fit((1000, 100), (500, 500)), (500, 50));
    }

    #[test]
    fn a_shrunk_size_is_never_zero() {
        assert_eq!(shrink_to_fit((10000, 1), (100, 100)), (100, 1));
    }

    #[test]
    fn a_plugin_that_takes_the_size_gets_it() {
        assert_eq!(fitting_size((2396, 1493), (2560, 1300), |w, h| Some((w, h))), Some((2086, 1300)));
    }

    #[test]
    fn a_plugin_that_rounds_up_is_asked_again_smaller() {
        // sizes come in steps of 100, rounded up
        let round = |w: u32, h: u32| Some((w.div_ceil(100) * 100, h.div_ceil(100) * 100));
        let got = fitting_size((2000, 1500), (1250, 950), round).unwrap();
        assert!(got.0 <= 1250 && got.1 <= 950, "{got:?}");
    }

    #[test]
    fn a_plugin_that_refuses_gets_none() {
        assert_eq!(fitting_size((2000, 1500), (1000, 1000), |_, _| None), None);
    }

    #[test]
    fn a_plugin_that_never_comes_inside_gets_none() {
        assert_eq!(fitting_size((2000, 1500), (1000, 1000), |_, _| Some((2000, 1500))), None);
    }

    #[test]
    fn a_plugin_that_rounds_after_taking_a_size_is_asked_again() {
        // takes a size, then ends up 1 taller than it was given (a real plugin's zoom rounding)
        let mut applied = vec![];
        let got = resize_to_fit((2396, 1493), (1597, 995), |w, h| Some((w, h)), |w, h| {
            applied.push((w, h));
            (w, h + 1)
        });
        assert!(got.0 <= 1597 && got.1 <= 995, "{got:?}");
        assert_eq!(applied.len(), 2, "{applied:?}");
    }

    #[test]
    fn a_plugin_that_refuses_keeps_its_size() {
        assert_eq!(resize_to_fit((2000, 1500), (1000, 1000), |_, _| None, |_, _| panic!("not applied")), (2000, 1500));
    }

    #[test]
    fn a_zero_answer_gets_none() {
        assert_eq!(fitting_size((2000, 1500), (1000, 1000), |_, _| Some((0, 0))), None);
    }
}
