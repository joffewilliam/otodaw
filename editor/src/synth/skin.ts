// The synth's own look: wooden end cheeks with brass screws, a matte black panel printed in cream,
// bakelite knobs with silver caps, metal toggles, tube screens, a keyboard with a felt strip. These
// are the instrument's colours, the same in the dark and the light theme (as track colours are),
// so they live here and not in theme_model.ts. synth.css reads them as variables; the theme test
// (tests/theme.test.ts) knows these names from SKIN.

const noise = (freq: string, seed: number, matrix: string) =>
  `url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='600' height='300'%3E%3Cfilter id='n'%3E%3CfeTurbulence type='fractalNoise' baseFrequency='${freq}' numOctaves='2' seed='${seed}'/%3E%3CfeColorMatrix values='${matrix}'/%3E%3C/filter%3E%3Crect width='100%25' height='100%25' filter='url(%23n)'/%3E%3C/svg%3E")`;

/** Every colour and texture of the synth, by variable name (`--sy-panel` and so on). */
export const SKIN: Record<string, string> = {
  // the panel and its print
  "sy-panel": "#161617",
  "sy-panel-grain": noise("0.9 0.9", 2, "0 0 0 0 1 0 0 0 0 1 0 0 0 0 1 0.09 0 0 0 0"),
  "sy-ink": "#e8e2d0",
  "sy-ink-dim": "#cfc9b8",
  "sy-ink-line": "#e8e2d099",
  "sy-white": "#ffffff",
  "sy-black": "#000000",
  // the wooden sides and brass screws
  "sy-wood": "linear-gradient(90deg, #4a2810, #94592a 35%, #7a4720 65%, #432409)",
  "sy-wood-grain": noise("0.5 0.012", 7, "0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0.75 0 0 0 0"),
  "sy-wood-rings": "repeating-linear-gradient(91deg, transparent 0 9px, #00000026 9px 10px, transparent 10px 23px)",
  "sy-brass": "radial-gradient(circle at 35% 30%, #e8c98a, #9a7434 55%, #4f3812)",
  "sy-slot": "#1d1e21",
  // tube screens and readout windows
  "sy-glass": "#030605",
  "sy-bezel": "#2b2b2d",
  "sy-grid": "#0c1614",
  "sy-window": "#060606",
  "sy-window-edge": "#3a3a3c",
  "sy-hot": "#ffd166",
  // knobs: bakelite body, silver cap
  "sy-knob": "radial-gradient(circle at 50% 30%, #3c3c3f, #0b0b0c 72%)",
  "sy-knob-ring": "#1d1d1f",
  "sy-cap": "radial-gradient(circle at 38% 30%, #ffffff, #b9bcc2 45%, #62656b)",
  // toggle switches
  "sy-toggle-nut": "radial-gradient(circle at 40% 35%, #c9ccd1, #55585e)",
  "sy-toggle-lever": "linear-gradient(90deg, #7c8087, #f4f5f6 45%, #8d9096)",
  "sy-led-off": "#3a3d44",
  // the label tape and the preset button
  "sy-tape": "#ebe6d6",
  "sy-tape-ink": "#1b1b1c",
  // keyboard and wheels
  "sy-key": "linear-gradient(#f6f6f2, #e6e6e0 82%, #b4b4ad)",
  "sy-key-black": "linear-gradient(90deg, #050505, #2f3034 28%, #111111 70%, #000000)",
  "sy-felt": "#6b1414",
  "sy-keybed": "#060606",
  "sy-wheel-well": "#040405",
  "sy-wheel": "linear-gradient(#0a0a0b, #5f6269 46%, #7a7d84 50%, #34363b 64%, #070708)",
};

/** Put the skin's variables on `el`, and the track's colour (`--sy-track`), which the knob marks,
 * screen traces and lights take. */
export function applySkin(el: HTMLElement): void {
  for (const [k, v] of Object.entries(SKIN)) el.style.setProperty(`--${k}`, v);
}

export function setTrackColour(el: HTMLElement, colour: string): void {
  el.style.setProperty("--sy-track", colour);
}
