// The interface in the 12 languages of the Hangar family, one file each in `i18n/`. German uses
// "du".

import { de } from "./i18n/de";
import { el } from "./i18n/el";
import { en } from "./i18n/en";
import { es } from "./i18n/es";
import { fr } from "./i18n/fr";
import { it } from "./i18n/it";
import { ja } from "./i18n/ja";
import { pl } from "./i18n/pl";
import { pt } from "./i18n/pt";
import { ru } from "./i18n/ru";
import { tr } from "./i18n/tr";
import { zh } from "./i18n/zh";

export const LANGUAGES = [
  "de",
  "en",
  "el",
  "es",
  "fr",
  "it",
  "ja",
  "pl",
  "pt",
  "ru",
  "tr",
  "zh",
] as const;
export type Language = (typeof LANGUAGES)[number];

export type MessageKey = keyof typeof en;
/** A language with a missing or an unknown text does not compile. */
export type Messages = Record<MessageKey, string>;

export const MESSAGES: Record<Language, Messages> = {
  de,
  en,
  el,
  es,
  fr,
  it,
  ja,
  pl,
  pt,
  ru,
  tr,
  zh,
};

/** The first of the browser's languages the interface speaks, otherwise English. */
export function pickLanguage(preferred: readonly string[]): Language {
  for (const tag of preferred) {
    const base = tag.toLowerCase().split("-")[0];
    const found = LANGUAGES.find((language) => language === base);
    if (found) return found;
  }
  return "en";
}

export function translate(
  language: Language,
  key: MessageKey,
  values: Readonly<Record<string, string>> = {},
): string {
  return MESSAGES[language][key].replace(
    /\{(\w+)\}/g,
    (whole, name: string) => values[name] ?? whole,
  );
}
