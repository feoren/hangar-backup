import { describe, expect, it } from "vitest";

import { LANGUAGES, MESSAGES, pickLanguage, translate } from "./i18n";

const placeholders = (message: string) => (message.match(/\{\w+\}/g) ?? []).sort();

describe("i18n", () => {
  it("picks the browser's first known language", () => {
    expect(pickLanguage(["nl-NL", "de-AT", "en"])).toBe("de");
    expect(pickLanguage([])).toBe("en");
  });

  it("fills in the values", () => {
    expect(translate("de", "server.version", { version: "9.8.7" })).toBe("Serverversion 9.8.7");
  });

  it.each(LANGUAGES)("has every text with the same values in %s", (language) => {
    for (const [key, message] of Object.entries(MESSAGES[language])) {
      const original = Object.entries(MESSAGES.en).find(([other]) => other === key)?.[1];
      expect(message.trim(), key).not.toBe("");
      expect(placeholders(message), key).toEqual(placeholders(original ?? ""));
      expect(message, key).not.toMatch(/[\u2013\u2014]/);
    }
  });
});
