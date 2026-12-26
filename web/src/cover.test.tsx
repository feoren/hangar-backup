// The check before deleting: green only when all of a folder is backed up, and the way to the newest
// backup of a folder.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { findAt } from "./at";
import { AtPage } from "./AtPage";
import { fetchDevices, RUNS_PER_PAGE } from "./api";
import { CoverPage } from "./CoverPage";
import { DeviceSearchPage } from "./DeviceSearchPage";
import { notNamed, verdictOf, without, type Cover } from "./measure";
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

const BACKUP = { id: 7, jobId: 1, jobName: "A", backedUpAt: 1, kept: false };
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
    ["no backup is named", { backups: [] }, "unsure"],
    ["nothing is in it", { files: 0, covered: 0, backups: [] }, "empty"],
    ["nothing readable is in it", { files: 0, covered: 0, unreadable: 2 }, "unsure"],
  ])("when %s", (_, more, verdict) => {
    expect(verdictOf({ ...ALL, ...more })).toBe(verdict);
  });
});

it("counts what is not named, readable or not", () => {
  const closed = { path: "/b", size: 0, why: "unreadable" } as const;
  const rest = { ...ALL, files: 300, covered: 100, unreadable: 10 };
  // 200 are open and 10 not readable; the names hold 195 and 5 of them.
  const uncovered = [
    ...Array.from({ length: 195 }, () => LACKING),
    ...Array.from({ length: 5 }, () => closed),
  ];
  expect(notNamed({ ...rest, uncovered })).toBe(10);
  expect(notNamed({ ...ALL, covered: 1, unreadable: 1, uncovered: [LACKING, closed] })).toBe(0);
  expect(notNamed(ALL)).toBe(0);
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
    await show(<DeviceSearchPage id={1} query="" />);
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

const deviceOne = async () => {
  const answer = await fetchDevices();
  const device = answer.ok ? answer.value.find(({ id }) => id === 1) : undefined;
  if (!device) throw new Error("nothing invented");
  return device;
};

/** What the server has of these runs, each a complete backup of files unless it says otherwise. */
interface Made {
  id: number;
  job: number;
  damaged?: true;
  restorable?: false;
}

/** A computer with these backups and jobs; `opens` says what a backup answers for the folder. */
async function serveRuns(jobs: number[], made: Made[], opens: (id: number) => Response) {
  serveInvented();
  /** The first of a list, as the server says it. */
  const read = async (path: string) => {
    const list: unknown = await (await fetch(`/api/v1${path}`)).json();
    const one: unknown = Array.isArray(list) ? list[0] : null;
    if (typeof one !== "object" || one === null) throw new Error("nothing invented");
    return one;
  };
  const [likeRun, likeJob] = [await read("/runs?job_id=1&limit=1"), await read("/jobs")];
  const looked: number[] = [];
  serveInvented({}, ({ path: address }) => {
    const url = new URL(address, "http://x");
    const path = url.pathname;
    if (path === "/jobs") {
      return Response.json(jobs.map((id) => ({ ...likeJob, id, device_id: 1 })));
    }
    if (path === "/runs") {
      const asked = Number(url.searchParams.get("job_id"));
      const before = Number(url.searchParams.get("before") ?? Infinity);
      const page = made
        .filter((one) => one.job === asked && one.id < before)
        .sort((one, other) => other.id - one.id)
        .slice(0, RUNS_PER_PAGE)
        .map(({ id, job: job_id, damaged, restorable = true }) => ({
          ...likeRun,
          ...{ id, job_id, started_at: id, restorable },
          ...(damaged && { damaged }),
        }));
      return Response.json(page);
    }
    const snapshot = /^\/snapshots\/(\d+)\/entries/.exec(path)?.[1];
    if (snapshot === undefined) return undefined;
    looked.push(Number(snapshot));
    return opens(Number(snapshot));
  });
  return looked;
}

const many = (count: number, job: number, from: number, more: Partial<Made> = {}): Made[] =>
  Array.from({ length: count }, (_, index) => ({ id: from + index, job, ...more }));
const HAS = () => Response.json({ entries: [], next: null });
const LACKS = () => problem(404, "not_found");
const said = async () => {
  const answer = await findAt(1, "D:/Office");
  if (!answer.ok) return answer.error;
  const { backup, looked, all } = answer.value;
  return { backup, looked, all };
};

describe("the newest backup of a folder", () => {
  it("opens there", async () => {
    serveInvented();
    await show(<AtPage id={1} path={"D:\\Office\\Contracts"} />);
    await settle();
    expect(location.pathname).toMatch(/^\/backups\/\d+$/);
    expect(new URLSearchParams(location.search).get("path")).toBe("D:/Office/Contracts");
  });

  it("is found behind 50 newer backups of another job", async () => {
    const made = [...many(60, 1, 100), { id: 5, job: 2 }];
    const looked = await serveRuns([1, 2], made, (id) => (id === 5 ? HAS() : LACKS()));
    expect(await said()).toMatchObject({ backup: 5 });
    expect(looked.slice(0, 2)).toEqual([159, 5]);
    // Only so many of the newer ones are asked whether they have it too.
    expect(looked.length).toBe(22);
  });

  it("is the one of yesterday, not the last one of a job from weeks ago", async () => {
    const made: Made[] = [...many(3, 1, 100), { id: 5, job: 2 }];
    const looked = await serveRuns([1, 2], made, (id) => (id === 102 ? LACKS() : HAS()));
    expect(await said()).toMatchObject({ backup: 101 });
    expect(looked).toEqual([102, 5, 101]);
  });

  it("is found behind 50 newer runs of its job without a backup", async () => {
    const made = [...many(60, 1, 100, { restorable: false }), { id: 5, job: 1 }];
    await serveRuns([1], made, HAS);
    expect(await said()).toMatchObject({ backup: 5 });
  });

  it("is a good one behind a damaged one, and behind one that cannot be read", async () => {
    const made: Made[] = [
      { id: 9, job: 1, damaged: true },
      { id: 8, job: 1 },
      { id: 7, job: 1 },
    ];
    const looked = await serveRuns([1], made, (id) => (id === 7 ? HAS() : problem(410, "damaged")));
    expect(await said()).toMatchObject({ backup: 7 });
    expect(looked).toEqual([8, 7]);
  });

  it("is looked for in the newest of each job before the older ones", async () => {
    const made = [...many(3, 1, 10), ...many(2, 2, 1)];
    const looked = await serveRuns([1, 2], made, LACKS);
    expect(await said()).toEqual({ backup: null, looked: 5, all: true });
    expect(looked).toEqual([12, 2, 11, 10, 1]);
  });

  it("is only said not to be there when all were looked into", async () => {
    await serveRuns([1], many(30, 1, 1), LACKS);
    expect(await said()).toEqual({ backup: null, looked: 21, all: false });
    await serveRuns([1], many(21, 1, 1), LACKS);
    expect(await said()).toEqual({ backup: null, looked: 21, all: true });
    await serveRuns([1], [...many(1, 1, 1), { id: 2, job: 1, damaged: true }], LACKS);
    expect(await said()).toEqual({ backup: null, looked: 1, all: false });
    await serveRuns([1], many(2, 1, 1), (id) => (id === 2 ? problem(500, "internal") : LACKS()));
    expect(await said()).toEqual({ backup: null, looked: 1, all: false });
    await serveRuns([], [], LACKS);
    expect(await said()).toEqual({ backup: null, looked: 0, all: true });
  });

  it("does not go on asking once somebody is signed out", async () => {
    const looked = await serveRuns([1], many(9, 1, 1), () => problem(401, "signed_out"));
    expect(await said()).toBe("signed_out");
    expect(looked.length).toBe(1);
  });

  it("says what was looked into, and an error is no answer", async () => {
    await serveRuns([1], many(30, 1, 1), LACKS);
    await show(<AtPage id={1} path="D:/Office" />);
    for (let round = 0; round < 30; round += 1) await settle();
    const { name } = await deviceOne();
    expect(shown()).toContain(text("at.unsure.text", { device: name, count: 21 }));
    expect(shown()).not.toContain(text("at.none"));
    expect(location.pathname).toBe("/");
    clear();
    await serveRuns([1], many(1, 1, 1), LACKS);
    await show(<AtPage id={1} path="D:/Office" />);
    await settle();
    expect(shown()).toContain(text("at.none.text", { device: name }));
    clear();
    await serveRuns([1], many(2, 1, 1), () => problem(500, "internal"));
    await show(<AtPage id={1} path="D:/Office" />);
    await settle();
    expect(shown()).not.toContain(text("at.none"));
    expect(shown()).toContain(text("retry"));
    clear();
    serveInvented();
    await show(<AtPage id={99} path="D:/Office" />);
    expect(shown()).toContain(text("error.not_found"));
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
