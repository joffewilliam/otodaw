// The colours of the app: the two built-in themes, and the accent colour on top of either. No DOM
// and no imports, so `npm test` runs it in plain Node (tests/theme.test.ts). Every style sheet
// and every canvas takes its colours from these names (`var(--page)` in CSS; `C.page` in
// theme.ts for the canvases). The page side is theme.ts; the choice is kept in settings.toml
// under [theme] (editor/core/src/settings.rs).

export type Mode = "dark" | "light";
export const MODES: Mode[] = ["dark", "light"];

/** The colour names, in the order of the style sheets: dark and light value of each. */
export const PALETTE = {
  // surfaces, from the deepest to the highest
  "deep": ["#16181c", "#d5d9df"],
  "well": ["#17191d", "#ffffff"],
  "page": ["#1b1d22", "#e6e9ee"],
  "panel": ["#1f2126", "#f4f5f7"],
  "raised": ["#23262d", "#ffffff"],
  "bar": ["#25282f", "#e9ecf0"],
  "hover": ["#2a2d34", "#dde1e7"],
  "button": ["#31353e", "#dfe3e9"],
  "edge": ["#3a3f48", "#c3c8d0"],
  "line": ["#30343c", "#cfd3da"],
  "line-hi": ["#4a505b", "#aab0ba"],
  // text, from the strongest to the faintest
  "fg-max": ["#ffffff", "#000000"],
  "fg-0": ["#e3e6ea", "#1b1d22"],
  "fg-1": ["#d6d9de", "#262930"],
  "fg-2": ["#c9ced6", "#353a43"],
  "fg-3": ["#aeb4bd", "#4f5560"],
  "fg-4": ["#8b929c", "#6a717c"],
  "fg-5": ["#5c626c", "#8d939d"],
  // the accent: set by the accent colour (accentVars)
  "accent": ["#3d6fd8", "#3d6fd8"],
  "accent-hi": ["#5b8def", "#2f5fc4"],
  "accent-lo": ["#4a7be0", "#5b8def"],
  "accent-dim": ["#2b3550", "#cfdcf7"],
  "accent-line": ["#4a5f8f", "#8fa8d8"],
  "on-accent": ["#ffffff", "#ffffff"],
  // drawn parts: highlights, notes, piano keys, the white that sits on a clip
  "hl": ["#ffd66e", "#d99a00"],
  "note": ["#66aaff", "#2b7de0"],
  "note-hi": ["#ffc478", "#e0791a"],
  "key-white": ["#d9dce1", "#ffffff"],
  "key-black": ["#2a2d33", "#4a4f59"],
  "on-clip": ["#ffffff", "#ffffff"],
  // text on a pale clip colour (the dark theme has none: white there), and the dark behind
  // text and buttons that sit on a clip
  "on-pale": ["#ffffff", "#1b1d22"],
  "shade": ["#16181c", "#1b1d22"],
  "clip-off": ["#575c64", "#9aa0a8"],
  // state
  "bad": ["#e5745f", "#c2402a"],
  "bad-bg": ["#b8362d", "#b8362d"],
  "good": ["#7fc08f", "#2f8a46"],
  "good-bg": ["#2d4a3a", "#cfe9d7"],
  "warn": ["#d4b13f", "#a67c00"],
  "orange": ["#e0864a", "#c2621a"],
} as const satisfies Record<string, readonly [string, string]>;

type Camel<S extends string> = S extends `${infer A}-${infer B}` ? `${A}${Capitalize<Camel<B>>}` : S;
/** The names as the canvases read them: `fg-0` is `fg0`, `line-hi` is `lineHi`. */
export type Colours = { [K in keyof typeof PALETTE as Camel<K & string>]: string };
export const camel = (n: string) => n.replace(/-(\w)/g, (_, c: string) => c.toUpperCase());

/** The names the accent colour sets. */
export const ACCENT_NAMES = ["accent", "accent-hi", "accent-lo", "accent-dim", "accent-line", "on-accent"] as const;

const idx = (m: Mode) => (m === "dark" ? 0 : 1);

export function baseVars(mode: Mode): Record<string, string> {
  return Object.fromEntries(Object.entries(PALETTE).map(([k, v]) => [k, v[idx(mode)] as string]));
}

export const isAccent = (s: unknown): s is string => typeof s === "string" && /^#[0-9a-fA-F]{6}$/.test(s);

type Rgb = [number, number, number];
export const toRgb = (h: string): Rgb => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16)) as Rgb;
export const toHex = (c: Rgb) => "#" + c.map((v) => Math.round(Math.max(0, Math.min(255, v))).toString(16).padStart(2, "0")).join("");
const mix = (a: Rgb, b: Rgb, t: number): Rgb => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t];

/** WCAG relative luminance of `#rrggbb`. */
export function luminance(h: string): number {
  const f = (v: number) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  const [r, g, b] = toRgb(h);
  return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
}

/** WCAG contrast ratio of two colours, 1 to 21. */
export function contrast(a: string, b: string): number {
  const [x, y] = [luminance(a), luminance(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
}

/** The one of `choices` that reads best on `bg` (`#rrggbb`); the first wins a tie. Any other
 * background takes the first. */
export function readable(bg: string, choices: string[]): string {
  if (!isAccent(bg)) return choices[0];
  return choices.reduce((best, c) => (contrast(bg, c) > contrast(bg, best) ? c : best));
}

/** The accent names for one accent colour on a theme: lighter and darker shades of it, a tint to
 * sit under it, and the text colour that reads on it. */
export function accentVars(accent: string, mode: Mode): Record<string, string> {
  const a = toRgb(accent);
  const white: Rgb = [255, 255, 255], black: Rgb = [0, 0, 0];
  const page = toRgb(PALETTE["page"][idx(mode)]);
  const hi = mode === "dark" ? mix(a, white, 0.3) : mix(a, black, 0.25);
  const lo = mode === "dark" ? mix(a, white, 0.12) : mix(a, white, 0.25);
  return {
    "accent": accent.toLowerCase(),
    "accent-hi": toHex(hi),
    "accent-lo": toHex(lo),
    "accent-dim": toHex(mix(page, a, mode === "dark" ? 0.22 : 0.2)),
    "accent-line": toHex(mix(page, a, mode === "dark" ? 0.45 : 0.45)),
    "on-accent": contrast(accent, "#ffffff") >= contrast(accent, "#000000") ? "#ffffff" : "#000000",
  };
}

/** Every name with its value for a theme and an accent (null: the theme's own). */
export function themeVars(mode: Mode, accent: string | null): Record<string, string> {
  const v = baseVars(mode);
  return accent && isAccent(accent) ? { ...v, ...accentVars(accent, mode) } : v;
}

/** The style sheet text that sets the names on the page. */
export function themeCss(mode: Mode, accent: string | null): string {
  const v = themeVars(mode, accent);
  return `:root { color-scheme: ${mode}; ${Object.entries(v).map(([k, x]) => `--${k}: ${x};`).join(" ")} }`;
}

/** The names a style sheet's text uses (`var(--page)`), whether or not they are set there. */
export function namesUsed(css: string): string[] {
  return [...new Set([...css.matchAll(/var\(--([a-z0-9-]+)/g)].map((m) => m[1]))];
}

/** Colours written into a style sheet instead of a name (hex colours, rgb(), hsl()), outside comments. */
export function hardColours(css: string): string[] {
  const text = css.replace(/\/\*[\s\S]*?\*\//g, "");
  return [...text.matchAll(/#[0-9a-fA-F]{8}\b|#[0-9a-fA-F]{6}\b|#[0-9a-fA-F]{3}\b(?![\w-])|\bhsla?\(|\brgb\((?!\s*0\s*,\s*0\s*,\s*0)/g)].map((m) => m[0]);
}
