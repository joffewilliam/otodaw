// The theme on the page: puts the colour names on the page (a style element), keeps `C` for the
// canvases, and follows the choice in settings.toml. Rules and colours are in theme_model.ts.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { camel, isAccent, readable, themeCss, themeVars, toRgb, type Colours, type Mode } from "./theme_model";

/** The colours a canvas draws with. Read them when drawing; the values change with the theme. */
export const C = {} as Colours;

/** `colour` (`#rrggbb`) with the opacity `a`, for a canvas. */
export function alpha(colour: string, a: number): string {
  const [r, g, b] = toRgb(colour);
  return `rgba(${r},${g},${b},${a})`;
}

/** The text colour of `choices` that reads best on `bg`, for a canvas. */
export const ink = (bg: string, choices: string[]) => readable(bg, choices);

/** The text colour for a label drawn on a clip's colour. */
export const onColour = (bg: string) => readable(bg, [C.onClip, C.onPale]);

const KEEP = "theme.cache";
let mode: Mode = "dark";
let accent: string | null = null;

const style = document.createElement("style");
style.id = "theme";
document.head.append(style);

/** Show a theme: the style sheet, the canvases' colours, and a note for the parts that redraw. */
export function applyTheme(m: Mode, a: string | null) {
  mode = m === "light" ? "light" : "dark";
  accent = isAccent(a) ? a : null;
  style.textContent = themeCss(mode, accent);
  for (const [k, v] of Object.entries(themeVars(mode, accent))) (C as Record<string, string>)[camel(k)] = v;
  document.documentElement.dataset.theme = mode;
  window.dispatchEvent(new Event("themechange"));
  try {
    localStorage.setItem(KEEP, JSON.stringify({ mode, accent }));
  } catch {
    // no storage: the next start reads settings.toml
  }
}

export const currentTheme = () => ({ mode, accent });

type Saved = { theme?: { mode?: string; accent?: string | null } };

/** Read the theme from settings.toml. */
export async function loadTheme() {
  try {
    const s = await invoke<Saved>("settings_get");
    applyTheme(s.theme?.mode === "light" ? "light" : "dark", s.theme?.accent ?? null);
  } catch {
    // the settings file can't be read: the theme stays what it is
  }
}

/** Change the theme and keep it in settings.toml. */
export async function setTheme(m: Mode, a: string | null) {
  await invoke("settings_set", { patch: { theme: { mode: m, accent: a } } });
  applyTheme(m, a);
}

// first paint: the theme the last run ended with; settings.toml then says which is right
try {
  const c = JSON.parse(localStorage.getItem(KEEP) ?? "null") as { mode?: string; accent?: string | null } | null;
  applyTheme(c?.mode === "light" ? "light" : "dark", c?.accent ?? null);
} catch {
  applyTheme("dark", null);
}
void loadTheme();
void listen("ui-changed", () => void loadTheme());
