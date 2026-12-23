// The interface in the 12 languages of the Hangar family, one file each in `i18n/`. German uses
// "du". Only the language of the reader is loaded; English is always there, for when that fails.

import { en } from "./i18n/en";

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

export interface Translation {
  language: Language;
  messages: Messages;
}

type Load = () => Promise<Messages>;

const LOADERS: Record<Language, Load> = {
  de: async () => (await import("./i18n/de")).de,
  en: () => Promise.resolve(en),
  el: async () => (await import("./i18n/el")).el,
  es: async () => (await import("./i18n/es")).es,
  fr: async () => (await import("./i18n/fr")).fr,
  it: async () => (await import("./i18n/it")).it,
  ja: async () => (await import("./i18n/ja")).ja,
  pl: async () => (await import("./i18n/pl")).pl,
  pt: async () => (await import("./i18n/pt")).pt,
  ru: async () => (await import("./i18n/ru")).ru,
  tr: async () => (await import("./i18n/tr")).tr,
  zh: async () => (await import("./i18n/zh")).zh,
};

/** The texts of a language, or the English ones when they do not arrive. */
export async function loadTranslation(
  language: Language,
  load: Load = LOADERS[language],
): Promise<Translation> {
  try {
    return { language, messages: await load() };
  } catch {
    return { language: "en", messages: en };
  }
}

/** The first of the browser's languages the interface speaks, otherwise English. */
export function pickLanguage(preferred: readonly string[]): Language {
  for (const tag of preferred) {
    const base = tag.toLowerCase().split("-")[0];
    const found = LANGUAGES.find((language) => language === base);
    if (found) return found;
  }
  return "en";
}

/** What a text is filled with. A number is written the way the language writes it. */
export type Values = Readonly<Record<string, string | number>>;

/** Fills in `{name}`, and `{name?one=# file;other=# files}` with the form the number needs: the
 * categories are those of `Intl.PluralRules`, `#` is the number. */
export function translate(
  { language, messages }: Translation,
  key: MessageKey,
  values: Values = {},
): string {
  return messages[key].replace(
    /\{(\w+)(?:\?([^}]*))?\}/g,
    (whole, name: string, forms: string | undefined) => {
      const value = values[name];
      if (value === undefined) return whole;
      const written =
        typeof value === "number" ? new Intl.NumberFormat(language).format(value) : value;
      if (forms === undefined) return written;
      const chosen = new Intl.PluralRules(language).select(Number(value));
      return (pluralForms(forms).get(chosen) ?? pluralForms(forms).get("other") ?? "#").replace(
        "#",
        written,
      );
    },
  );
}

/** "one=# file;other=# files" by category. */
export const pluralForms = (forms: string) =>
  new Map(
    forms.split(";").map((form): [string, string] => {
      const at = form.indexOf("=");
      return [form.slice(0, at), form.slice(at + 1)];
    }),
  );
