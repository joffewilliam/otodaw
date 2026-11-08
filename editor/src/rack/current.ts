// The current pattern: the one the channel rack shows and the playlist's draw tool paints. The
// rack and the playlist are separate panels; this is the one value they share. No DOM.

let current = "";
const listeners = new Set<(name: string) => void>();

export const currentPattern = (): string => current;

export function setCurrentPattern(name: string): void {
  if (name === current) return;
  current = name;
  listeners.forEach((f) => f(name));
}

export function onCurrentPattern(f: (name: string) => void): void {
  listeners.add(f);
}
