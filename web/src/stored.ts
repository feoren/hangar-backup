// What this browser remembers. Nothing about the backups: only how the page looks here.

type Key = "theme" | "menu" | "seen-version" | "files" | "protection";

const name = (key: Key) => `hangar-backup-${key}`;

/** `null` also where the browser keeps nothing. */
export function remembered(key: Key): string | null {
  try {
    return localStorage.getItem(name(key));
  } catch {
    return null;
  }
}

export function remember(key: Key, value: string) {
  try {
    localStorage.setItem(name(key), value);
  } catch {
    // It holds until the page is closed.
  }
}
