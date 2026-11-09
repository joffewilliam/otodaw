// The playlist's scroll bar under the lanes: where its thumb sits for the view, and the view for a
// thumb position. Places are the timeline's place units (1 = song start); `x0` is the first place in
// view, `vis` how many places fit across the lanes, `end` the song's end place. The view may run
// half a place past the end (playlist/timeline.ts, clampView).

const MIN_THUMB = 24;

/// The first place the view may start at.
export const maxX0 = (vis: number, end: number) => Math.max(1, end - vis + 0.5);

/// The thumb in a track `trackW` px long: its left edge and width in px. The thumb fills the track
/// when the whole song is in view.
export function thumb(x0: number, vis: number, end: number, trackW: number): { left: number; width: number } {
  const max = maxX0(vis, end);
  if (!(trackW > 0)) return { left: 0, width: 0 };
  const span = max - 1 + vis;
  const width = Math.min(trackW, Math.max(MIN_THUMB, (trackW * vis) / span));
  if (max <= 1) return { left: 0, width: trackW };
  const f = Math.min(1, Math.max(0, (x0 - 1) / (max - 1)));
  return { left: f * (trackW - width), width };
}

/// The first place in view for a thumb whose left edge is `left` px: the inverse of `thumb`.
export function x0At(left: number, vis: number, end: number, trackW: number): number {
  const max = maxX0(vis, end);
  const { width } = thumb(1, vis, end, trackW);
  const room = trackW - width;
  if (max <= 1 || !(room > 0)) return 1;
  return 1 + Math.min(1, Math.max(0, left / room)) * (max - 1);
}

/// A press on the track away from the thumb: one view further toward the press, less a little so
/// the last places stay in sight.
export function page(x0: number, vis: number, end: number, toward: 1 | -1): number {
  return Math.min(maxX0(vis, end), Math.max(1, x0 + toward * vis * 0.9));
}
