import { pickLanguage, translate, type MessageKey } from "./i18n";

/** The browser's language, for the whole visit. */
export const language = pickLanguage(navigator.languages);

export function text(key: MessageKey, values?: Readonly<Record<string, string>>): string {
  return translate(language, key, values);
}
