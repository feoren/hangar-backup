import { describe, expect, it } from "vitest";

import type { PastRun } from "./api";
import { ago, bytes, duration, share } from "./format";
import { isBelow, lastName, parentOf, plainLines, shownPath, typedPath, wayTo } from "./paths";
import { parseRoute, snapshotAddress } from "./router";
import { lastDays, shownState } from "./RunParts";

describe("paths", () => {
  it("go up to the drive, the share or the root and no further", () => {
    expect(wayTo("C:/Users/me")).toEqual(["C:", "C:/Users", "C:/Users/me"]);
    expect(wayTo("//nas/share/x")).toEqual(["//nas/share", "//nas/share/x"]);
    expect(wayTo("/home/me")).toEqual(["/", "/home", "/home/me"]);
    for (const root of ["C:", "//nas/share", "/"]) {
      expect(parentOf(root)).toBeNull();
      expect(lastName(root)).toBe(root);
    }
  });

  it("are shown and typed as the system writes them", () => {
    expect(shownPath("C:", "windows")).toBe("C:\\");
    expect(shownPath("C:/a/b", "windows")).toBe("C:\\a\\b");
    expect(shownPath("/a\\b", "linux")).toBe("/a\\b");
    expect(typedPath(" C:\\a\\ ", "windows")).toBe("C:/a");
    expect(typedPath("C:\\", "windows")).toBe("C:");
    expect(typedPath("/", "linux")).toBe("/");
    expect(typedPath("/a\\b/", "linux")).toBe("/a\\b");
  });

  it("may be as deep as they like and cannot turn their direction", () => {
    expect(wayTo(`/${"a/".repeat(16_000)}b`).length).toBe(16_002);
    expect(shownPath("/photo\u202egnp.exe", "linux")).toBe("/photo\ufffdgnp.exe");
  });

  it("show where a sign stands that nobody sees, and leave usual names alone", () => {
    for (const hidden of ["\u200b", "\u00ad", "\n", "\u2028", "\u3164", "\ufeff", "\u{e0001}"]) {
      expect(shownPath(`/bill${hidden}.pdf`, "linux")).toBe("/bill\ufffd.pdf");
    }
    expect(plainLines("no such file\r\n\tat \u202egnp")).toBe("no such file\n at \ufffdgnp");
    // A Persian name, a family and a heart as emojis, the flag of Wales.
    const flag = "\u{1f3f4}\u{e0067}\u{e0062}\u{e0077}\u{e006c}\u{e0073}\u{e007f}";
    for (const name of [
      "\u0645\u06cc\u200c\u062e\u0648\u0627\u0647\u0645",
      "\u{1f468}\u200d\u{1f469}",
      "\u2764\ufe0f",
      flag,
    ]) {
      expect(shownPath(`/${name}`, "linux")).toBe(`/${name}`);
    }
  });

  it("are below a folder only behind a slash", () => {
    expect(isBelow("C:/a/b", "C:/a")).toBe(true);
    expect(isBelow("C:/ab", "C:/a")).toBe(false);
    expect(isBelow("C:/a", "C:/a")).toBe(false);
    expect(isBelow("/a", "/")).toBe(true);
  });
});

describe("addresses", () => {
  it("name a page, and nothing else does", () => {
    expect(parseRoute("/")).toEqual({ page: "overview" });
    expect(parseRoute("/jobs/3/edit")).toEqual({ page: "edit_job", id: 3 });
    for (const address of ["//", "/jobs/x", "/jobs/1/", "/nothing"]) {
      expect(parseRoute(address), address).toEqual({ page: "missing" });
    }
  });

  it("keep every character of a path", () => {
    const path = "C:/a & b/100% #1?/ü+";
    expect(parseRoute(snapshotAddress(4, path))).toEqual({
      page: "snapshot",
      id: 4,
      path,
      partition: null,
    });
    expect(parseRoute(snapshotAddress(4, null))).toEqual({
      page: "snapshot",
      id: 4,
      path: null,
      partition: null,
    });
  });
});

describe("numbers", () => {
  it("get a fitting unit", () => {
    expect(bytes(999)).toMatch(/^999/);
    expect(bytes(1500)).toMatch(/^1.5/);
    expect(bytes(25_400_000)).toMatch(/^25/);
  });

  it("show times", () => {
    expect(duration(59.6)).toBe("1:00");
    expect(duration(3725)).toBe("1:02:05");
    // The clock of the server may be ahead.
    expect(ago(2000, 1_000_000)).toBe(ago(1000, 1_000_000));
  });
});

describe("the strip of a job", () => {
  const now = new Date(2026, 2, 30, 1, 0).getTime();
  const past = (startedAt: Date, state: PastRun["state"], kind: PastRun["kind"]): PastRun => ({
    id: startedAt.getTime(),
    jobId: 1,
    kind,
    state,
    startedAt: startedAt.getTime() / 1000,
    restorable: state === "succeeded",
    filesSkipped: 0,
  });

  it("has a day for each of the last 30, also when the clock changes", () => {
    const days = lastDays([], now);
    expect(days.length).toBe(30);
    expect(days.every(({ startMs }) => new Date(startMs).getHours() === 0)).toBe(true);
    expect(new Date(days[29]?.startMs ?? 0).getDate()).toBe(30);
  });

  it("shows the best backup of a day", () => {
    const day = new Date(2026, 2, 29, 12);
    const good = past(day, "succeeded", "full");
    const history = [past(day, "failed", "full"), past(day, "succeeded", "incremental"), good];
    const days = lastDays([...history, past(new Date(2026, 1, 1), "succeeded", "full")], now);
    expect(days[28]?.run).toBe(good);
    expect(days.filter(({ run }) => run).length).toBe(1);
  });

  it("tells a backup with a note from one with gaps, and shows damage", () => {
    const run = { ...past(new Date(now), "warnings", "full"), restorable: true };
    expect(shownState(run)).toBe("noted");
    expect(shownState({ ...run, filesSkipped: 2 })).toBe("warnings");
    expect(shownState({ ...run, damaged: true })).toBe("damaged");
  });

  it("prefers a small backup that is there to a full one that was deleted", () => {
    const day = new Date(2026, 2, 29, 12);
    const deleted = { ...past(day, "succeeded", "full"), restorable: false };
    const small = past(day, "succeeded", "incremental");
    expect(lastDays([small, deleted], now)[28]?.run).toBe(small);
    expect(shownState(deleted)).toBe("removed");
    expect(shownState(past(day, "failed", "full"))).toBe("failed");
  });
});

it("rounds a share down, but not below what it is", () => {
  const number = (part: number) => Number(/\d+/.exec(share(part))?.[0]);
  expect([0.29, 0.57, 0.938, 0.999, 1].map(number)).toEqual([29, 57, 93, 99, 100]);
});
