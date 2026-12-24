import { describe, expect, it } from "vitest";

import agent from "../../agent/src/exclude.rs?raw";
import type { Platform } from "./api";
import { hits, leftOut, takesAlong } from "./exclude";

const hit = (patterns: string[], path: string, platform: Platform = "linux") =>
  patterns.some((pattern) => hits(pattern, path, platform));

/** The examples of the agent's own tests, taken from there: `assert!(hit(&e, "/a"))` and so on. */
function examples() {
  const found: { patterns: string[]; path: string; is: boolean; platform: Platform }[] = [];
  const strings = (code: string) =>
    [...code.matchAll(/"((?:[^"\\]|\\.)*)"/g)].map(([, said = ""]) => said.replace(/\\(.)/g, "$1"));
  for (const test of agent.split("#[test]").slice(1)) {
    const platform = /fn windows_/.test(test) ? "windows" : "linux";
    let shared: string[] = [];
    for (const line of test.split("\n")) {
      const made = /let e = excludes\(&\[(.*)\]\)/.exec(line);
      if (made) shared = strings(made[1] ?? "");
      const asked = /assert!\((!?)hit\((?:&e|&excludes\(&\[(.*)\]\)), "(.*)"\)\)/.exec(line);
      if (!asked) continue;
      const [, not, own, path = ""] = asked;
      const patterns = own === undefined ? shared : strings(own);
      found.push({ patterns, path: path.replace(/\\(.)/g, "$1"), is: not === "", platform });
    }
  }
  return found;
}

describe("the patterns of a job", () => {
  it("mean the same as at the agent", () => {
    const all = examples();
    expect(all.length).toBeGreaterThanOrEqual(27);
    for (const { patterns, path, is, platform } of all) {
      expect(hit(patterns, path, platform), `${patterns.join(" ")} on ${path}`).toBe(is);
    }
  });

  it("read stars and bytes as the agent does", () => {
    expect(hit(["**"], "/a/b")).toBe(true);
    expect(hit(["/a/**"], "/a/b/c")).toBe(true);
    expect(hit(["/a/**"], "/a")).toBe(false);
    expect(hit(["**/**/x"], "/a/x")).toBe(true);
    expect(hit(["/a/**/**/x"], "/a/x")).toBe(true);
    // One sign is one byte, and only A to Z have no case on Windows.
    expect(hit(["?"], "/\u00e4")).toBe(false);
    expect(hit(["??"], "/\u00e4")).toBe(true);
    expect(hit(["\u00c4"], "C:/\u00e4", "windows")).toBe(false);
    expect(hit([""], "/a")).toBe(false);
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
