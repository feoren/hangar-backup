import { describe, expect, it } from "vitest";

import rules from "../../crates/hangar-backup-protocol/src/pattern.rs?raw";
import type { Platform } from "./api";
import { hits, leftOut, takesAlong } from "./exclude";

const hit = (patterns: string[], path: string, platform: Platform = "linux") =>
  patterns.some((pattern) => hits(pattern, path, platform));

/** The examples of the Rust tests, taken from there: lines like `("*.tmp", "/a/x.tmp", true),`. */
function examples() {
  const read = (code = "", raw = false) =>
    raw
      ? code
      : code
          .replace(/\\u\{([0-9a-f]+)\}/g, (_, hex: string) =>
            String.fromCodePoint(parseInt(hex, 16)),
          )
          .replaceAll("\\\\", "\\");
  return rules.split("#[test]").flatMap((test) => {
    const platform: Platform = /fn windows_/.test(test) ? "windows" : "linux";
    const lines = test.matchAll(/^ *\((r?)"(.*?)", "(.*?)", (true|false)\),$/gm);
    return [...lines].map(([, raw, pattern, path, is]) => ({
      pattern: read(pattern, raw === "r"),
      path: read(path),
      is: is === "true",
      platform,
    }));
  });
}

describe("the patterns of a job", () => {
  it("mean the same as at the agent and the server", () => {
    const all = examples();
    expect(all.filter(({ platform }) => platform === "linux").length).toBeGreaterThanOrEqual(29);
    expect(all.filter(({ platform }) => platform === "windows").length).toBeGreaterThanOrEqual(5);
    for (const { pattern, path, is, platform } of all)
      expect(hits(pattern, path, platform), `${pattern} on ${path}`).toBe(is);
  });

  it("read stars as they do", () => {
    expect(hit(["**"], "/a/b")).toBe(true);
    expect(hit(["**/**/x"], "/a/x")).toBe(true);
    expect(hit(["/a/**/**/x"], "/a/x")).toBe(true);
    expect(hit(["??"], "/\u00e4")).toBe(false);
  });

  it("are quick with many stars", () => {
    expect(hit([`${"*a".repeat(40)}b`], `/${"a".repeat(250)}`)).toBe(false);
    const begun = performance.now();
    expect(hit(["*a".repeat(500)], `/${"a".repeat(1000)}b`)).toBe(false);
    expect(performance.now() - begun).toBeLessThan(3000);
  });
});

describe("what a job leaves out", () => {
  const job = (...excludes: string[]) => ({ paths: ["D:/Office"], excludes });
  const out = (path: string, ...excludes: string[]) => leftOut(path, job(...excludes), "windows");

  it("is told apart by the pattern that does it", () => {
    const path = "D:/Office/Recordings";
    expect(out(path)).toBeNull();
    expect(out(path, "d:\\office\\recordings")).toBe("itself");
    expect(out(`${path}/May`, path)).toBe("above");
    for (const other of ["Recordings", "D:/Office/*", "**/rec*", `${path}/*`, "Office", "D:/*"]) {
      expect(out(path, other), other).toBe("pattern");
      // Taking back the one for just this folder would not bring it back.
      expect(out(path, path, other), other).toBe("pattern");
    }
    expect(out(path, "*.tmp", `${path}/May`, "Recording")).toBeNull();
    // Some of what is in it, not all.
    for (const some of ["*k*", "*a*n*", "??"]) expect(out(path, some), some).toBeNull();
  });

  it("does not look above the folders of the job", () => {
    expect(leftOut("/home/a/x", { paths: ["/home/a"], excludes: ["home"] }, "linux")).toBeNull();
  });

  it("says whether a folder comes along", () => {
    expect(takesAlong("d:/OFFICE/a", job(), "windows")).toBe(true);
    expect(takesAlong("D:/Office", job(), "windows")).toBe(true);
    expect(takesAlong("D:/Office", job("Office"), "windows")).toBe(false);
    expect(takesAlong("D:/Offices", job(), "windows")).toBe(false);
    expect(takesAlong("D:", job(), "windows")).toBe(false);
  });
});
