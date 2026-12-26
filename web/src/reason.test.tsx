import { afterEach, describe, expect, it } from "vitest";

import codes from "../../crates/hangar-backup-protocol/src/reason.rs?raw";
import { LANGUAGES } from "./i18n";
import { loadSentences, reasonTexts } from "./reason";
import { RunPage } from "./Runs";
import { en } from "./reasons/en";
import { clear, DEVICE, RUN, serve, settle, show, shown } from "./testing";

const known = [...codes.matchAll(/^pub const [A-Z_]+: &str = "([a-z_]+)";/gm)].map(
  ([, code = ""]) => code,
);

afterEach(clear);

describe("the sentences for reasons", () => {
  it("finds the codes of the protocol", () => {
    expect(known.length).toBeGreaterThanOrEqual(55);
    expect(new Set(known).size).toBe(known.length);
  });

  it.each(LANGUAGES)("are there in %s for every code and for no other", async (language) => {
    const sentences = await loadSentences(language);
    if (!sentences) throw new Error("no sentences");
    const own = Object.keys(sentences).filter((key) => !key.startsWith("detail."));
    expect(own.sort()).toEqual([...known].sort());
    expect(Object.keys(sentences).sort()).toEqual(Object.keys(en).sort());
    for (const [key, sentence] of Object.entries(sentences)) {
      expect(sentence, key).not.toMatch(/[\u2013\u2014]/);
      // What the system says never lands in the middle of a sentence.
      if (key.startsWith("detail.")) expect(sentence, key).toMatch(/\{detail\}$/);
      else expect(sentence, key).not.toContain("{");
    }
    if (language !== "en") expect(sentences.silent).not.toBe(en.silent);
  });

  it("fall back to English when a language does not arrive", async () => {
    expect(await loadSentences("de", () => Promise.reject(new Error("gone")))).toBe(en);
  });

  it("name what comes with a reason after the sentence", () => {
    const said = reasonTexts(en, { code: "hook_after_exit", detail: "3" }, "ended");
    expect(said).toEqual({ sentence: en.hook_after_exit, detail: "Exit code: 3" });
    expect(reasonTexts(en, { code: "file_unreadable", detail: "denied" }, "x").detail).toBe(
      "Message: denied",
    );
    expect(reasonTexts(en, { code: "file_unreadable", detail: "a\nb" }, "x").detail).toBe(
      "Message: a\nb",
    );
    // A name has no lines.
    const script = { code: "hook_after_owed", detail: "a\n.ps1" };
    expect(reasonTexts(en, script, "x").detail).toContain("a\ufffd.ps1");
    expect(reasonTexts(en, { code: "drive_moved", detail: "F:" }, "x").detail).toBe(
      "It is now: F:",
    );
    expect(reasonTexts(en, { code: "hook_after_owed", detail: "a.ps1" }, "x").detail).toBe(
      "Script: a.ps1",
    );
    // Signs that `replace` would read stay what they are.
    expect(reasonTexts(en, { code: "file_unreadable", detail: "$& $1 $$" }, "x").detail).toBe(
      "Message: $& $1 $$",
    );
  });

  it("leave the message to a code nobody knows", () => {
    const said = { sentence: "the moon is wrong", detail: null };
    expect(reasonTexts(en, { code: "moon", detail: "full" }, "the moon is wrong")).toEqual(said);
    expect(reasonTexts(en, { code: "constructor", detail: null }, "the moon is wrong")).toEqual(
      said,
    );
    expect(reasonTexts(en, null, "the moon is wrong")).toEqual(said);
    expect(reasonTexts(null, { code: "silent", detail: null }, "the moon is wrong")).toEqual(said);
  });
});

describe("the page of a run", () => {
  const page = (run: object) => {
    serve(({ path }) =>
      path === "/devices"
        ? Response.json([DEVICE])
        : path === "/runs/7"
          ? Response.json({ ...RUN, ...run })
          : undefined,
    );
    return show(<RunPage id={7} />);
  };

  it("says why it ended and what is wrong with a file", async () => {
    await page({
      state: "failed",
      message: "the server cannot be reached",
      reason: { code: "server_unreachable", detail: "connection refused" },
      warnings: [
        { path: "C:/a.pst", message: "in use", reason: { code: "file_in_use" } },
        { path: "C:/b", message: "a new thing", reason: { code: "brand_new" } },
      ],
    });
    await settle();
    expect(shown()).toContain(en.server_unreachable);
    expect(shown()).toContain("Message: connection refused");
    expect(shown()).not.toContain("the server cannot be reached");
    expect(shown()).toContain(en.file_in_use);
    expect(shown()).toContain("a new thing");
  });

  it("says that a backup is complete although the script after it failed", async () => {
    await page({
      state: "warnings",
      stats: { ...RUN.stats, files_skipped: 0 },
      warnings: [],
      message: "the program after the backup: it ended with exit code 1",
      reason: { code: "hook_after_exit", detail: "1" },
    });
    await settle();
    expect(document.querySelector(".subtitle")?.textContent).toContain("Complete, with a note");
    expect(shown()).not.toContain("With gaps");
    expect(shown()).toContain(en.hook_after_exit);
  });

  it("says what started it", async () => {
    await page({ trigger: "connected" });
    expect(shown()).toContain("Started by");
    expect(shown()).toContain("Drive connected");
  });

  it("believes the backup itself that it is damaged", async () => {
    await page({ damaged: true });
    expect(shown()).toContain("This backup is damaged");
  });
});
