/// `12 KB`, `1.4 MB`.
export function sizeLabel(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

/// The status line after opening a backup.
export function openedNote(changed: boolean, time: string): string {
  return changed ? `Opened the backup from ${time}` : "The song already is that backup";
}
