import { describe, expect, it } from "vitest";

import { LANGUAGES, pickLanguage, translate } from "./i18n";

describe("i18n", () => {
  it("picks the browser's first known language", () => {
    expect(pickLanguage(["nl-NL", "de-AT", "en"])).toBe("de");
    expect(pickLanguage([])).toBe("en");
  });

  it("fills in the version in every language", () => {
    for (const language of LANGUAGES) {
      expect(translate(language, "server.up", { version: "9.8.7" }), language).toContain("9.8.7");
    }
  });
});
