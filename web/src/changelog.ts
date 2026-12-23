// What each version brought, from `changelog.json`: the newest first, every line in all languages.
// Loaded when somebody opens it. The code always carries the upcoming version; it has no date until it is released.

import entries from "./changelog.json";
import type { Language } from "./i18n";

export interface Entry {
  version: string;
  /** `2026-12-17`, or `null` before the release. */
  date: string | null;
  items: Record<Language, string>[];
}

/** A line without one of the languages does not compile. */
export const CHANGELOG: Entry[] = entries;
