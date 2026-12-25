// The check before deleting: green only when all of a folder is backed up, and the way to the newest
// backup of a folder.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { inOrder } from "./at";
import { AtPage } from "./AtPage";
import { fetchRuns, type Run } from "./api";
import { CoverPage } from "./CoverPage";
import { DevicePage } from "./DevicePage";
import { verdictOf, without, type Cover } from "./measure";
import { QuickSearch } from "./QuickSearch";
import { coverAddress, parseRoute } from "./router";
import { click, clear, problem, sent, serveInvented, settle, show, shown, type } from "./testing";
import { text } from "./text";

beforeEach(() => {
  history.replaceState(null, "", "/");
});
afterEach(() => {
  vi.useRealTimers();
  clear();
});

const BACKUP = { id: 7, jobId: 1, jobName: "A", backedUpAt: 1, kept: false, damaged: false };
const ALL: Cover = {
  files: 2,
  bytes: 10,
  covered: 2,
  unreadable: 0,
  partial: false,
  uncovered: [],
  backups: [BACKUP],
};
const LACKING = { path: "/a", size: 1, why: "missing" } as const;

describe("the verdict", () => {
  it.each<[string, Partial<Cover>, string]>([
    ["all", {}, "all"],
    ["one is missing", { covered: 1, uncovered: [LACKING] }, "missing"],
    ["the list was cut off", { covered: 1 }, "missing"],
    ["the time was not enough", { partial: true }, "unsure"],
    ["not enough time, and one missing", { partial: true, uncovered: [LACKING] }, "unsure"],
    ["one is not readable", { unreadable: 1 }, "unsure"],
    [
      "only an unreadable one is left",
      { covered: 1, uncovered: [{ ...LACKING, why: "unreadable" }] },
      "unsure",
    ],
    ["only a damaged backup", { backups: [{ ...BACKUP, damaged: true }] }, "unsure"],
    ["no backup is named", { backups: [] }, "unsure"],
    ["nothing is in it", { files: 0, covered: 0, backups: [] }, "empty"],
    ["nothing readable is in it", { files: 0, covered: 0, unreadable: 2 }, "unsure"],
  ])("when %s", (_, more, verdict) => {
    expect(verdictOf({ ...ALL, ...more })).toBe(verdict);
  });
});

it("takes the ticked groups off, and never below nothing", () => {
  const measured = {
    files: 10,
    bytes: 100,
    unreadable: 0,
    partial: false,
    bytesPerSecond: null,
    groups: [
      { id: "a", files: 4, bytes: 30 },
      { id: "b", files: 9, bytes: 90 },
    ],
  };
  expect(without(measured, ["a"])).toEqual({ files: 6, bytes: 70 });
  expect(without(measured, ["a", "b"])).toEqual({ files: 0, bytes: 0 });
});

const result = () => document.querySelector<HTMLElement>(".cover")?.dataset.verdict;

describe("the check before deleting", () => {
  it("keeps the backups when everything is in them", async () => {
    serveInvented();
    await show(<CoverPage id={1} path="D:/Office/Contracts" />);
    expect(result()).toBe("all");
    expect(shown()).toContain(text("cover.how"));
    expect(shown()).toContain(text("cover.keep.why"));
    await click(text("cover.keep"));
    expect(sent.at(-1)?.path).toMatch(/^\/snapshots\/\d+\/keep/);
    expect(JSON.stringify(sent.at(-1)?.body)).toContain("Contracts");
    expect(shown()).toContain(text("cover.kept"));
    expect(shown()).not.toContain(text("cover.keep.why"));
  });

  it("says what is missing and offers no green light", async () => {
    serveInvented();
    await show(<CoverPage id={1} path="D:/Office" />);
    expect(result()).toBe("missing");
    expect(shown()).toContain("Budget 2027.xlsx");
    expect(shown()).toContain(text("cover.why.changed"));
    expect(shown()).not.toContain(text("cover.keep"));
    const link = [...document.querySelectorAll("a")].find(
      (one) => one.textContent === text("cover.back_up"),
    );
    expect(parseRoute(link?.getAttribute("href") ?? "")).toMatchObject({ paths: ["D:/Office"] });
  });

  it("is not sure when the time was not enough", async () => {
    serveInvented();
    await show(<CoverPage id={1} path="D:" />);
    expect(result()).toBe("unsure");
    expect(shown()).toContain(text("cover.partial"));
    expect(shown()).not.toContain(text("cover.keep"));
  });

  it("stays with the button when only one of two backups could be kept", async () => {
    const one = (id: number) => ({
      snapshot_id: id,
      job_id: id,
      job_name: `Job ${String(id)}`,
      backed_up_at: 1,
      kept: false,
      damaged: false,
    });
    const answer = {
      files: 1,
      bytes: 1,
      covered: 1,
      unreadable: 0,
      partial: false,
      uncovered: [],
      snapshots: [one(5), one(6)],
    };
    serveInvented({}, ({ path, method }) => {
      if (path.endsWith("/cover")) return Response.json(answer);
      if (method === "GET") return undefined;
      if (path.startsWith("/snapshots/5")) return new Response(null, { status: 204 });
      return path.startsWith("/snapshots/6") ? problem(404, "not_found") : undefined;
    });
    await show(<CoverPage id={1} path="D:/x" />);
    await click(text("cover.keep"));
    expect(document.querySelectorAll(".kept").length).toBe(1);
    expect(shown()).toContain(text("cover.keep"));
    expect(shown()).not.toContain(text("cover.kept"));
    expect(shown()).toContain(text("error.not_found"));
  });

  it("asks again after an error, and nothing of a computer that is off", async () => {
    serveInvented({}, ({ path }) => (path.endsWith("/cover") ? problem(504, "silent") : undefined));
    await show(<CoverPage id={1} path="D:/Office" />);
    expect(shown()).toContain(text("error.silent"));
    await click(text("cover.again"));
    expect(sent.length).toBe(2);
    clear();
    serveInvented();
    await show(<CoverPage id={2} path="C:/x" />);
    expect(shown()).toContain(text("cover.offline"));
    expect(sent.length).toBe(0);
  });

  it("takes the folder from the picker into the address", async () => {
    serveInvented();
    await show(<CoverPage id={1} path={null} />);
    expect(sent.length).toBe(0);
    await click(text("cover.choose"));
    const field = document.querySelector<HTMLInputElement>("dialog .inline input");
    if (!field) throw new Error("no field");
    type(field, "D:\\Office");
    await click(text("picker.go"));
    await click(text("picker.this"));
    expect(`${location.pathname}${location.search}`).toBe(coverAddress(1, "D:/Office"));
  });

  it("is reached from the computer and by its words in the quick search", async () => {
    serveInvented();
    await show(<DevicePage id={1} />);
    expect(document.querySelector(`a[href="${coverAddress(1)}"]`)).not.toBeNull();
    clear();
    serveInvented();
    await show(<QuickSearch close={() => undefined} />);
    await settle();
    expect(shown()).not.toContain(text("cover"));
    const field = document.querySelector<HTMLInputElement>("dialog input");
    if (field) type(field, text("cover"));
    await settle();
    expect(shown()).toContain(text("cover"));
  });
});

describe("the newest backup of a folder", () => {
  it("opens there", async () => {
    serveInvented();
    await show(<AtPage id={1} path={"D:\\Office\\Contracts"} />);
    await settle();
    expect(location.pathname).toMatch(/^\/backups\/\d+$/);
    expect(new URLSearchParams(location.search).get("path")).toBe("D:/Office/Contracts");
  });

  it("is said not to be there, and an error is no answer", async () => {
    serveInvented();
    await show(<AtPage id={1} path="D:/Elsewhere" />);
    for (let round = 0; round < 10; round += 1) await settle();
    expect(shown()).toContain(text("at.none"));
    expect(location.pathname).toBe("/");
    clear();
    serveInvented({}, ({ path }) =>
      path.includes("/entries") ? problem(500, "internal") : undefined,
    );
    await show(<AtPage id={1} path="D:/Office" />);
    expect(shown()).not.toContain(text("at.none"));
    expect(shown()).toContain(text("retry"));
    clear();
    serveInvented();
    await show(<AtPage id={99} path="D:/Office" />);
    expect(shown()).toContain(text("error.not_found"));
  });

  it("looks first into the newest of each job, and not into what cannot be opened", async () => {
    serveInvented();
    const runs = await fetchRuns({ job: 1, before: null });
    const like = runs.ok ? runs.value[0] : undefined;
    if (!like) throw new Error("nothing invented");
    const run = (id: number, jobId: number, more: Partial<Run> = {}): Run => ({
      ...like,
      id,
      jobId,
      startedAt: id,
      restorable: true,
      ...more,
    });
    const some = [
      run(1, 1),
      run(9, 1),
      run(8, 1),
      run(2, 2),
      run(10, 1, { restorable: false }),
      run(11, 1, { damaged: true }),
      run(12, 3, { image: true }),
    ];
    expect(inOrder(some).map(({ id }) => id)).toEqual([9, 2, 8, 1]);
  });
});

it("knows the addresses", () => {
  expect(parseRoute("/start")).toEqual({ page: "start" });
  expect(parseRoute(coverAddress(3))).toEqual({ page: "cover", id: 3, path: null });
  expect(parseRoute(coverAddress(3, "C:/a & b"))).toEqual({
    page: "cover",
    id: 3,
    path: "C:/a & b",
  });
  expect(parseRoute("/devices/3/at?path=C%3A%2Fa")).toEqual({ page: "at", id: 3, path: "C:/a" });
  expect(parseRoute("/devices/3/at").page).toBe("missing");
});
