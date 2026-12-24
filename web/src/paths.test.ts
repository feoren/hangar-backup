import { expect, it } from "vitest";

import { pathBelow, placeOf } from "./paths";

it("says where a found file lies from the folder the backup starts with", () => {
  expect(placeOf("C:/Users/me/work/a.txt", ["C:/Users/me"])).toEqual({
    folder: "C:/Users/me/work",
    shown: "me/work",
  });
  expect(placeOf("/home/x/a.txt", ["/home"]).shown).toBe("home/x");
  expect(placeOf("//nas/share/docs/a.txt", ["//nas/share/docs"]).shown).toBe("docs");
  // A name that only starts the same is another folder.
  expect(placeOf("/ab/c/x", ["/a", "/ab"]).shown).toBe("ab/c");
});

it("keeps the whole path where the short one would not say enough", () => {
  const twins = ["C:/a/work", "D:/b/work"];
  expect(placeOf("D:/b/work/x/a.txt", twins).shown).toBe("D:/b/work/x");
  // A drive, a share and the root have nothing above them.
  expect(placeOf("C:/x/a.txt", ["C:"]).shown).toBe("C:/x");
  expect(placeOf("//nas/share/x/a.txt", ["//nas/share"]).shown).toBe("//nas/share/x");
  expect(placeOf("/x/a.txt", ["/"]).shown).toBe("/x");
});

it("leads to the start of the backup for a file the job names itself", () => {
  expect(placeOf("C:/Users/me/a.txt", ["C:/Users/me/a.txt"])).toEqual({
    folder: null,
    shown: "C:/Users/me",
  });
});

it("stays below the folder that was given", () => {
  expect(pathBelow("D:/Office", "", "windows")).toBe("D:/Office");
  expect(pathBelow("D:/Office", " \\Back\\today\\ ", "windows")).toBe("D:/Office/Back/today");
  expect(pathBelow("/", "srv", "linux")).toBe("/srv");
  // On Linux a backslash is a character like any other.
  expect(pathBelow("/srv", "a\\b", "linux")).toBe("/srv/a\\b");
  for (const typed of ["..", "a/../..", ".", "...", "C:/Windows", "a:stream"]) {
    expect(pathBelow("D:/Office", typed, "windows"), typed).toBeNull();
  }
});
