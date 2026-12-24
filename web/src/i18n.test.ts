import { describe, expect, it } from "vitest";

import { LANGUAGES, loadTranslation, pickLanguage, pluralForms, translate } from "./i18n";
import { en } from "./i18n/en";

/** The names of the values, each once: a plural may stand where another language has none. */
const placeholders = (message: string) =>
  [...new Set([...message.matchAll(/\{(\w+)[^}]*\}/g)].map((match) => match[1]))].sort();

describe("i18n", () => {
  it("picks the browser's first known language", () => {
    expect(pickLanguage(["nl-NL", "de-AT", "en"])).toBe("de");
    expect(pickLanguage([])).toBe("en");
  });

  it("fills in the values", async () => {
    const german = await loadTranslation("de");
    expect(translate(german, "server.version", { version: "9.8.7" })).toBe("Serverversion 9.8.7");
  });

  it("speaks English when the texts of a language do not arrive", async () => {
    const lost = await loadTranslation("de", () => Promise.reject(new Error("offline")));
    expect(lost).toEqual({ language: "en", messages: en });
  });

  it("uses the form a number needs", async () => {
    const said = async (language: "de" | "pl" | "ja", count: number) =>
      translate(await loadTranslation(language), "delete.several", { count });
    expect(await said("de", 1)).toBe("1 Backup löschen");
    expect(await said("de", 1200)).toBe("1.200 Backups löschen");
    expect(await said("pl", 3)).toBe("Usuń 3 kopie");
    expect(await said("pl", 5)).toBe("Usuń 5 kopii");
    expect(await said("ja", 1)).toBe("1 件のバックアップを削除");
  });

  it.each(LANGUAGES)("says in %s how long the boot stick stays connected", async (language) => {
    const { messages } = await loadTranslation(language);
    const numbers = messages["rescue.code.expires"].match(/\d+/g);
    // Days at most, and hours without reading.
    expect(numbers?.filter((one) => one !== "1")).toEqual(["7", "24"]);
  });

  it.each(LANGUAGES)("has every text with the same values in %s", async (language) => {
    const { messages, language: loaded } = await loadTranslation(language);
    expect(loaded).toBe(language);
    const rules = new Intl.PluralRules(language);
    const needed = new Set(Array.from({ length: 201 }, (_, count) => rules.select(count)));
    for (const [key, message] of Object.entries(messages)) {
      const original = Object.entries(en).find(([other]) => other === key)?.[1];
      expect(message.trim(), key).not.toBe("");
      expect(placeholders(message), key).toEqual(placeholders(original ?? ""));
      expect(message, key).not.toMatch(/[\u2013\u2014]/);
      for (const [, forms = ""] of message.matchAll(/\{\w+\?([^}]*)\}/g)) {
        const known = pluralForms(forms);
        for (const category of [...needed, "other"])
          expect([...known.keys()], key).toContain(category);
        expect(
          [...known.values()].every((form) => form.trim() !== ""),
          key,
        ).toBe(true);
      }
    }
  });
});
