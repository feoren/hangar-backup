import {
  loadTranslation,
  pickLanguage,
  translate,
  type Language,
  type MessageKey,
  type Values,
} from "./i18n";

// Nothing is drawn before this is here, so no page flashes in another language.
const translation = await loadTranslation(pickLanguage(navigator.languages));

/** The language of the interface, for the whole visit. */
export const language: Language = translation.language;

export function text(key: MessageKey, values?: Values): string {
  return translate(translation, key, values);
}

/** In small letters and without accents, as people type: "schlussel" finds "Schlüssel". */
export const simple = (said: string) =>
  said.normalize("NFD").replace(/\p{M}/gu, "").toLocaleLowerCase(language);

/** Tells the page its language and whether its times end in "AM" and "PM", which take more room. */
export function describePage() {
  const page = document.documentElement;
  page.lang = language;
  const { hour12 } = new Intl.DateTimeFormat(language, { hour: "numeric" }).resolvedOptions();
  page.dataset["clock"] = hour12 ? "12" : "24";
}
