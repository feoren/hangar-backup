// Getting files back with ease: trials, comparing, previews, ZIPs, the search through every backup
// and moving to a new computer.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ChangesPage } from "./ChangesPage";
import { DeviceSearchPage } from "./DeviceSearchPage";
import { fetchDevices, fetchJobs, type BrowseEntry } from "./api";
import { count } from "./format";
import { trialOutcome } from "./ease";
import { EditJob } from "./JobForm";
import { concerns, homeOf, homeThere, isAboveHomes } from "./move";
import { MovedPage, MovePage } from "./MovePage";
import { Overview } from "./Overview";
import { en } from "./reasons/en";
import { changesAddress, movedAddress, parseRoute, searchAddress } from "./router";
import { JobPage } from "./Runs";
import { SnapshotPage } from "./SnapshotPage";
import {
  clear,
  click,
  pick,
  problem,
  sent,
  serveInvented,
  settle,
  show,
  shown,
  type,
} from "./testing";
import { object, text as string } from "./check";
import type * as wire from "./wire";
import { text } from "./text";
import { Trial, TrialPlan } from "./Trials";

beforeEach(() => {
  history.replaceState(null, "", "/");
});
afterEach(() => {
  vi.useRealTimers();
  clear();
});

/** Always the same day, so that every backup keeps its number. */
const NOW = 1_797_508_800;
const invented = (...[options, first]: Parameters<typeof serveInvented>) => {
  serveInvented({ clock: () => NOW, offsetMinutes: 60, ...options }, first);
};

const anyId: unknown = expect.stringMatching(/^[0-9a-f]{32}$/);

const requestIdOf = object<wire.MoveRequest, string>((body) => body("request_id", string));

const at = () => location.pathname + location.search;
const press = (key: string) => {
  act(() => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
  });
  return settle();
};
const names = () =>
  [...document.querySelectorAll(".entries .entry-open")].map((one) => one.textContent);
const dialog = () => document.querySelector("dialog");
const button = (label: string) =>
  [...document.querySelectorAll("button")].find((one) => one.textContent === label);

const change = (path: string, what: string, more: object = {}) => ({
  path,
  what,
  type: "file",
  size: 2000,
  size_before: what === "changed" ? 1000 : null,
  modified_ns: 1_797_000_000_000_000_000,
  ...more,
});

describe("addresses", () => {
  it("come back as what they were made of", () => {
    expect(parseRoute(changesAddress(7, 5))).toEqual({ page: "changes", id: 7, since: 5 });
    expect(parseRoute(changesAddress(7, null))).toEqual({ page: "changes", id: 7, since: null });
    const query = "50% & more #1";
    expect(parseRoute(searchAddress(2, query))).toEqual({ page: "search", id: 2, query });
    expect(parseRoute(movedAddress(2, [4, 5], []))).toEqual({
      page: "moved",
      id: 2,
      jobs: [4, 5],
      restores: [],
    });
  });

  it("drop what is no number", () => {
    expect(parseRoute("/backups/7/changes?since=../1")).toMatchObject({ since: null });
    expect(parseRoute("/devices/2/moved?jobs=4,x,&restores=-1")).toMatchObject({
      jobs: [4],
      restores: [],
    });
  });
});

describe("comparing two backups", () => {
  it("begins with the backup before and takes back what is gone from the older one", async () => {
    invented();
    await show(<ChangesPage id={348} since={null} />);
    expect(names()).toContain("Price list 2025.xlsx");
    await click(text("changes.removed"));
    expect(names()).toEqual(["Price list 2025.xlsx"]);
    await pick("Price list 2025.xlsx");
    await click(text("restore"));
    await act(async () => {
      dialog()?.querySelector("form")?.requestSubmit();
      await Promise.resolve();
    });
    await settle();
    expect(sent.at(-1)).toMatchObject({
      method: "POST",
      path: "/snapshots/343/restore",
      header: "1",
      body: { paths: ["D:/Office/Price list 2025.xlsx"] },
    });
  });

  it("puts a changed file beside the one that is there, unless told otherwise", async () => {
    invented({}, ({ path }) =>
      path.includes("/changes?")
        ? Response.json({ changes: [change("D:/Office/One.txt", "changed")], next: null })
        : undefined,
    );
    await show(<ChangesPage id={348} since={null} />);
    await pick("One.txt");
    await click(text("restore"));
    expect(shown()).not.toContain(text("restore.keep.stays"));
    await click(text("restore.keep"));
    expect(shown()).toContain(text("restore.keep.stays"));
    await click(text("restore.keep_both"));
    await act(async () => {
      dialog()?.querySelector("form")?.requestSubmit();
      await Promise.resolve();
    });
    await settle();
    expect(sent.at(-1)?.body).toMatchObject({ existing: "keep_both" });
  });

  it("says that it selects only what is shown while there is more", async () => {
    const page = (next: string | null) =>
      Response.json({
        changes: Array.from({ length: 60 }, (_, index) =>
          change(`D:/Office/${next ?? "last"} ${String(index)}.txt`, "changed"),
        ),
        next,
      });
    let left = 1;
    invented({}, ({ path }) => {
      if (!path.includes("/changes?")) return undefined;
      left -= 1;
      return page(left >= 0 ? "more" : null);
    });
    await show(<ChangesPage id={348} since={null} />);
    expect(shown()).toContain(text("changes.pick_shown"));
    expect(shown()).not.toContain(text("changes.pick_all"));
  });

  it("says why more than a thousand cannot be selected, and what to do", async () => {
    invented({}, ({ path }) =>
      path.includes("/changes?")
        ? Response.json({
            changes: Array.from({ length: 1001 }, (_, index) =>
              change(`D:/Office/${String(index)}.txt`, "changed"),
            ),
            next: null,
          })
        : undefined,
    );
    await show(<ChangesPage id={348} since={null} />);
    expect(shown()).not.toContain(text("changes.too_many", { count: count(1000) }));
    for (let page = 0; page < 10; page += 1) await click(text("more"));
    expect(shown()).toContain(text("changes.too_many", { count: count(1000) }));
    expect(document.querySelector('.notice a[href^="/backups/343"]')).not.toBeNull();
  }, 60_000);

  it("offers nothing to take back for a file that is new", async () => {
    invented();
    await show(<ChangesPage id={348} since={null} />);
    // With its count: the label of the newer backup begins the same.
    await click(`${text("changes.added")}1`);
    expect(names()).toEqual(["2026-1043.pdf"]);
    expect(document.querySelectorAll(".entries .pick input")).toHaveLength(0);
  });

  it("reads on behind a page without any change", async () => {
    const asked: string[] = [];
    invented({}, ({ path }) => {
      if (!path.includes("/changes?")) return undefined;
      asked.push(new URLSearchParams(path.split("?")[1]).get("cursor") ?? "");
      if (asked.length === 1) return Response.json({ changes: [], next: "a b&c" });
      return Response.json({ changes: [change("D:/Office/Late.txt", "changed")], next: null });
    });
    await show(<ChangesPage id={348} since={null} />);
    await settle();
    expect(asked).toEqual(["", "a b&c"]);
    expect(names()).toEqual(["Late.txt"]);
  });

  it("says that nothing changed only at the end", async () => {
    invented({}, ({ path }) =>
      path.includes("/changes?") ? Response.json({ changes: [], next: null }) : undefined,
    );
    await show(<ChangesPage id={348} since={null} />);
    expect(shown()).toContain(text("changes.none"));
  });

  it("goes on after an error where it stopped", async () => {
    let broken = true;
    invented({}, ({ path }) => {
      if (!path.includes("/changes?")) return undefined;
      if (!path.includes("cursor=")) {
        return Response.json({ changes: [change("D:/Office/One.txt", "changed")], next: "2" });
      }
      return broken
        ? problem(500, "internal")
        : Response.json({ changes: [change("D:/Office/Two.txt", "removed")], next: null });
    });
    await show(<ChangesPage id={348} since={null} />);
    await settle();
    expect(names()).toEqual(["One.txt"]);
    expect(document.querySelector('[role="alert"] .error')).not.toBeNull();
    broken = false;
    await click(text("retry"));
    expect(names()).toEqual(["One.txt", "Two.txt"]);
  });

  it("says when two backups cannot be compared", async () => {
    invented({}, ({ path }) =>
      path.includes("/changes?") ? problem(422, "snapshots") : undefined,
    );
    await show(<ChangesPage id={348} since={343} />);
    expect(shown()).toContain(text("error.snapshots"));
  });

  it("is one step away from the warning about many changed files", async () => {
    invented({ alarms: true });
    await show(<Overview />);
    await click(text("alarm.changes"));
    const route = parseRoute(at());
    if (route.page !== "changes") throw new Error("not the comparison");
    expect(route.since).not.toBeNull();
    clear();
    await show(<ChangesPage {...route} />);
    await click(text("changes.changed"));
    expect(names().length).toBeGreaterThan(50);
  });
});

describe("previews", () => {
  const folder = "D:/Office";
  const preview = (answer: () => Response) => {
    invented({}, ({ path }) => (path.includes("/preview?") ? answer() : undefined));
  };
  const plain = (body: string, more: Record<string, string> = {}) =>
    new Response(body, { headers: { "content-type": "text/plain; charset=utf-8", ...more } });

  it("shows markup from a file as the text it is", async () => {
    preview(() => plain('<img src="x" onerror="alert(1)"><script>1</script>'));
    await show(<SnapshotPage id={348} path={folder} />);
    await click("Budget 2027.xlsx");
    expect(dialog()?.querySelector("pre")?.textContent).toContain("<script>1</script>");
    expect(dialog()?.querySelectorAll(".preview img, .preview script")).toHaveLength(0);
    expect(shown()).not.toContain(text("preview.cut"));
  });

  it("says when only the beginning is shown", async () => {
    preview(() => plain("first line", { "hangar-backup-cut": "1" }));
    await show(<SnapshotPage id={348} path={folder} />);
    await click("Budget 2027.xlsx");
    expect(shown()).toContain(text("preview.cut"));
  });

  it("goes to the next and the last file with the arrow keys and stays there", async () => {
    preview(() => plain("text"));
    await show(<SnapshotPage id={348} path={folder} />);
    await click("Budget 2027.xlsx");
    const title = () => dialog()?.querySelector("h2")?.textContent;
    expect(title()).toBe("Budget 2027.xlsx");
    await press("ArrowRight");
    expect(title()).toBe("Floor plan.pdf");
    for (let step = 0; step < 4; step += 1) await press("ArrowRight");
    expect(title()).toBe("Project plan.docx");
    const after = document.querySelector<HTMLElement>(`[aria-label="${text("preview.after")}"]`);
    after?.focus();
    expect(after?.getAttribute("aria-disabled")).toBe("true");
    expect(document.activeElement).toBe(after);
    await press("ArrowLeft");
    expect(title()).toBe("Floor plan.pdf");
  });

  it("loads a picture as a picture and says so when it is none", async () => {
    preview(() => new Response("x", { headers: { "content-type": "image/webp" } }));
    await show(<SnapshotPage id={348} path={folder} />);
    await click("Budget 2027.xlsx");
    const picture = () => dialog()?.querySelector("img");
    const address =
      /^\/api\/v1\/snapshots\/348\/preview\?path=D%3A%2FOffice%2FBudget\+2027\.xlsx&ticket=(.+)$/;
    const ticket = () => address.exec(picture()?.getAttribute("src") ?? "")?.[1];
    const first = ticket();
    expect(first).toBeDefined();
    const fail = async () => {
      act(() => {
        picture()?.dispatchEvent(new Event("error"));
      });
      await settle();
    };
    // The server may just have had no room for it: it is asked once more, with a new ticket.
    await fail();
    expect(ticket()).toBeDefined();
    expect(ticket()).not.toBe(first);
    expect(shown()).not.toContain(text("preview.broken"));
    await fail();
    expect(shown()).toContain(text("preview.broken"));
  });

  it("does not take a drawing that can hold scripts for a picture", async () => {
    preview(() => new Response("<svg/>", { headers: { "content-type": "image/svg+xml" } }));
    await show(<SnapshotPage id={348} path={folder} />);
    await click("Budget 2027.xlsx");
    expect(dialog()?.querySelector(".preview img, .preview iframe")).toBeNull();
  });

  it("says that a browser without a viewer shows no PDF, and still offers the download", async () => {
    Object.defineProperty(navigator, "pdfViewerEnabled", { value: false, configurable: true });
    preview(() => new Response("x", { headers: { "content-type": "application/pdf" } }));
    await show(<SnapshotPage id={348} path={folder} />);
    await click("Floor plan.pdf");
    expect(shown()).toContain(text("preview.pdf"));
    expect(dialog()?.querySelector("a[download]")?.getAttribute("download")).toBe("Floor plan.pdf");
  });

  it.each([
    [415, "no_preview"],
    [413, "too_large"],
  ] as const)("is friendly about a %i", async (status, code) => {
    preview(() => problem(status, code));
    await show(<SnapshotPage id={348} path={folder} />);
    await click("Budget 2027.xlsx");
    expect(shown()).toContain(text(`error.${code}`));
    expect(shown()).toContain(text("preview.instead"));
  });
});

it("saves the open folder and each one in it as a ZIP", async () => {
  invented();
  await show(<SnapshotPage id={348} path="D:/Office" />);
  const links = [...document.querySelectorAll('a[href*="/zip"]')].map((one) =>
    one.getAttribute("href"),
  );
  const offset = `offset_minutes=${String(0 - new Date().getTimezoneOffset())}`;
  expect(links).toContain(`/api/v1/snapshots/348/zip?path=D%3A%2FOffice&${offset}`);
  expect(links).toContain(`/api/v1/snapshots/348/zip?path=D%3A%2FOffice%2FContracts&${offset}`);
});

describe("the search through every backup", () => {
  const found = (path: string, more: object = {}) => ({
    path,
    type: "file",
    size: 10,
    modified_ns: 1_797_000_000_000_000_000,
    snapshot_id: 343,
    job_id: 1,
    backed_up_at: 1_797_418_800,
    in_newest: true,
    ...more,
  });
  /** Answers part after part, each only when the test says so. */
  const parts = () => {
    const waiting: { cursor: string | null; answer: (response: Response) => void }[] = [];
    invented();
    const usual = fetch;
    vi.stubGlobal("fetch", (address: string, init?: RequestInit) => {
      if (!address.includes("/search?")) return usual(address, init);
      const cursor = new URLSearchParams(address.split("?")[1]).get("cursor");
      return new Promise<Response>((resolve) => {
        waiting.push({ cursor, answer: resolve });
      });
    });
    return {
      waiting,
      next: async (body: object | Response) => {
        waiting
          .shift()
          ?.answer(body instanceof Response ? body : Response.json({ incomplete: false, ...body }));
        await settle();
      },
    };
  };

  it("shows what is found while it goes on, and what is no longer there", async () => {
    const { waiting, next } = parts();
    await show(<DeviceSearchPage id={1} query="plan" />);
    await next({ found: [found("D:/Office/Plan.txt")], next: "12", searched: 12, total: 80 });
    expect(names()).toEqual(["Plan.txt"]);
    expect(shown()).toContain(text("search.progress", { done: count(12), total: count(80) }));
    expect(waiting.map(({ cursor }) => cursor)).toEqual(["12"]);
    await next({
      found: [found("D:/Office/Old plan.txt", { in_newest: false })],
      next: null,
      searched: 80,
      total: 80,
    });
    expect(names()).toEqual(["Plan.txt", "Old plan.txt"]);
    expect(shown()).toContain(text("search.gone"));
    expect(document.querySelector("progress")).toBeNull();
    expect(waiting).toHaveLength(0);
  });

  it("stops when told to, keeps what it has and goes on from there", async () => {
    const { waiting, next } = parts();
    await show(<DeviceSearchPage id={1} query="plan" />);
    await next({ found: [found("D:/Office/Plan.txt")], next: "12", searched: 12, total: 80 });
    await click(text("cancel"));
    // The answer to what was asked before comes too late and changes nothing.
    await next({ found: [found("D:/Office/Late.txt")], next: null, searched: 80, total: 80 });
    expect(names()).toEqual(["Plan.txt"]);
    expect(shown()).toContain(text("search.stopped", { done: count(12), total: count(80) }));
    await click(text("browse.search.more"));
    expect(waiting.map(({ cursor }) => cursor)).toEqual(["12"]);
  });

  it("keeps what it found when the server fails, and tries again", async () => {
    const { waiting, next } = parts();
    await show(<DeviceSearchPage id={1} query="plan" />);
    await next({ found: [found("D:/Office/Plan.txt")], next: "12", searched: 12, total: 80 });
    await next(problem(500, "internal"));
    expect(names()).toEqual(["Plan.txt"]);
    expect(document.querySelector('[role="alert"] .error')).not.toBeNull();
    await click(text("browse.search.more"));
    expect(waiting).toHaveLength(1);
  });

  it("says when nothing was found, only at the end", async () => {
    const { next } = parts();
    await show(<DeviceSearchPage id={1} query="xyz" />);
    await next({ found: [], next: "12", searched: 12, total: 80 });
    expect(shown()).not.toContain(text("browse.search.none", { query: "xyz" }));
    await next({ found: [], next: null, searched: 80, total: 80 });
    expect(shown()).toContain(text("browse.search.none", { query: "xyz" }));
  });

  it("restores a deleted file from the newest backup that has it", async () => {
    invented();
    await show(<DeviceSearchPage id={1} query="price list" />);
    for (let part = 0; part < 20; part += 1) await settle();
    expect(names()).toContain("Price list 2025.xlsx");
    await click(text("restore"));
    await act(async () => {
      dialog()?.querySelector("form")?.requestSubmit();
      await Promise.resolve();
    });
    await settle();
    expect(sent.at(-1)?.path).toBe("/snapshots/343/restore");
  });

  it("says until the end that a damaged backup was passed over", async () => {
    const { next } = parts();
    await show(<DeviceSearchPage id={1} query="plan" />);
    await next({ found: [], next: "12", searched: 12, total: 80, incomplete: true });
    await next({ found: [], next: null, searched: 80, total: 80 });
    expect(shown()).toContain(text("search.incomplete"));
  });

  it("asks nothing without a word to look for", async () => {
    invented();
    await show(<DeviceSearchPage id={1} query="" />);
    expect(document.querySelector(".entries")).toBeNull();
    const input = document.querySelector<HTMLInputElement>('input[type="search"]');
    if (!input) throw new Error("no field");
    type(input, "  lease ");
    await act(async () => {
      input.form?.requestSubmit();
      await Promise.resolve();
    });
    expect(parseRoute(at())).toMatchObject({ page: "search", query: "lease" });
  });
});

describe("trials", () => {
  const known = async (job: number) => {
    const [devices, jobs] = await Promise.all([fetchDevices(), fetchJobs()]);
    if (!devices.ok || !jobs.ok) throw new Error("nothing known");
    const one = jobs.value.find(({ id }) => id === job);
    const device = devices.value.find(({ id }) => id === one?.deviceId);
    if (!one || !device) throw new Error("no such job");
    return { job: one, device };
  };
  const last = (more: object) => ({
    settings: { every_days: 7 },
    jobs: [
      {
        job_id: 1,
        snapshot_id: 338,
        finished_at: NOW - 90_000,
        files: 18,
        bytes: 3000,
        failed: 0,
        message: null,
        ...more,
      },
    ],
  });

  it("starts one, waits for the answer and shows the new result", async () => {
    let now = NOW;
    let done = false;
    invented({ clock: () => now }, ({ path }) =>
      path === "/trials" && !done
        ? Response.json({ settings: { every_days: 7 }, jobs: [] })
        : undefined,
    );
    const { job, device } = await known(1);
    await show(<Trial job={job} device={device} hasBackup />);
    expect(shown()).toContain(text("trial.never"));
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const wait = (ms: number) =>
      act(async () => {
        await vi.advanceTimersByTimeAsync(ms);
      });
    act(() => {
      button(text("check.start"))?.click();
    });
    await wait(10);
    expect(sent.at(-1)?.path).toBe("/jobs/1/trial");
    expect(shown()).toContain(text("trial.running"));
    expect(button(text("check.start"))?.getAttribute("aria-disabled")).toBe("true");
    await wait(1600);
    expect(shown()).toContain(text("trial.running"));
    now += 60;
    done = true;
    await wait(1600);
    expect(shown()).toContain(text("trial.good"));
    expect(shown()).not.toContain(text("trial.running"));
  });

  it("says loudly that files did not come back and what to do", async () => {
    invented({}, ({ path }) =>
      path === "/trials" ? Response.json(last({ failed: 2 })) : undefined,
    );
    const { job, device } = await known(1);
    await show(<Trial job={job} device={device} hasBackup />);
    expect(shown()).toContain(text("trial.failed", { count: count(2) }));
    expect(shown()).toContain(text("trial.next"));
    expect(shown()).not.toContain(text("trial.good"));
  });

  it("tells the four outcomes apart", () => {
    const outcome = (files: number, failed: number, message: string | null) =>
      trialOutcome({ jobId: 1, snapshotId: 1, finishedAt: 1, bytes: 1, files, failed, message });
    expect(outcome(5, 0, null)).toBe("good");
    expect(outcome(5, 1, null)).toBe("wrong");
    expect(outcome(0, 1, "damaged list")).toBe("wrong");
    expect(outcome(0, 0, "disk full")).toBe("untried");
    expect(outcome(0, 0, null)).toBe("nothing");
  });

  it.each([
    { files: 0, failed: 0 },
    { files: 18, failed: 2 },
  ])("says why in the words of the reader: %o", async (counts) => {
    const reason = { code: "no_space_for_trial", detail: "os error 112" };
    invented({}, ({ path }) =>
      path === "/trials" ? Response.json(last({ ...counts, message: "raw", reason })) : undefined,
    );
    const { job, device } = await known(1);
    await show(<Trial job={job} device={device} hasBackup />);
    await settle();
    expect(shown()).toContain(en.no_space_for_trial);
    expect(shown()).toContain("Message: os error 112");
    expect(shown()).not.toContain("raw");
  });

  it("says calmly that one was not possible, only at the job", async () => {
    const untried = () => {
      invented({}, ({ path }) =>
        path === "/trials" ? Response.json(last({ files: 0, message: "disk full" })) : undefined,
      );
    };
    untried();
    const { job, device } = await known(1);
    await show(<Trial job={job} device={device} hasBackup />);
    expect(shown()).toContain(text("trial.untried"));
    expect(shown()).toContain("disk full");
    expect(shown()).toContain(text("trial.untried.next"));
    expect(shown()).not.toContain(text("trial.good"));
    expect(document.querySelector(".notice")).toBeNull();
    clear();
    untried();
    await show(<TrialPlan />);
    expect(shown()).not.toContain(text("trials.trouble"));
    expect(shown()).not.toContain(text("trials.good"));
    clear();
    untried();
    await show(<Overview />);
    expect(shown()).not.toContain(text("health.why.trial"));
    expect(shown()).not.toContain("disk full");
  });

  it.each(["trial_unproven", "trial_unanswered"] as const)(
    "says without alarm that nothing was tried: %s",
    async (code) => {
      invented({}, ({ path }) =>
        path === "/trials"
          ? Response.json(last({ files: 0, message: "raw", reason: { code, detail: null } }))
          : undefined,
      );
      const { job, device } = await known(1);
      await show(<Trial job={job} device={device} hasBackup />);
      await settle();
      expect(shown()).toContain(text("trial.untried"));
      expect(shown()).toContain(en[code]);
      expect(shown()).toContain(text("trial.untried.next"));
      expect(shown()).not.toContain(text("trial.good"));
      expect(document.querySelector(".notice")).toBeNull();
    },
  );

  it("does not claim that a backup is missing when none of its files can be tried", async () => {
    invented({}, ({ path }) => (path === "/jobs/1/trial" ? problem(409, "no_backup") : undefined));
    const { job, device } = await known(1);
    await show(<Trial job={job} device={device} hasBackup />);
    await click(text("check.start"));
    expect(document.querySelector('.trial [role="alert"]')?.textContent).toBe(
      "No file to try was found. Either there is no backup yet, or no file with content was found in it.",
    );
  });

  it("shows a good one from before the damage only calmly, with its date", async () => {
    const facts = () => document.querySelector(".trial .setting-state")?.textContent;
    const green = () => document.querySelector(".trial .ok-line");
    /** The check ended an hour ago and found this backup damaged; the trial ended at `finished`. */
    const found = (backup: number, finished: number) => {
      invented({ damaged: [backup] }, ({ path }) => {
        if (path === "/trials") return Response.json(last({ finished_at: finished }));
        if (path !== "/check") return undefined;
        const result = { checked: 9, bytes: 9, repaired: 0, damaged: 1, snapshots: [backup] };
        return Response.json({
          settings: { every_days: 30 },
          running: null,
          last: { started_at: NOW - 7200, finished_at: NOW - 3600, ...result },
        });
      });
    };
    found(348, NOW - 90_000);
    await show(<JobPage id={1} />);
    expect(document.querySelector(".notice.damaged")).not.toBeNull();
    expect(green()).toBeNull();
    expect(facts()).toContain(text("browse.files.some", { count: count(18) }));
    clear();
    // Tried since then, with a backup that is whole.
    found(348, NOW - 60);
    await show(<JobPage id={1} />);
    expect(green()).not.toBeNull();
    clear();
    // A few good files do not make a damaged backup whole.
    found(338, NOW - 60);
    await show(<JobPage id={1} />);
    expect(green()).toBeNull();
    clear();
    // The damage is in a backup of no concern to this job.
    found(1_000_000, NOW - 90_000);
    await show(<JobPage id={1} />);
    expect(green()).not.toBeNull();
    clear();
    found(348, NOW - 90_000);
    await show(<TrialPlan />);
    expect(shown()).not.toContain(text("trials.good"));
  });

  it("says that there was no file to try", async () => {
    invented({}, ({ path }) =>
      path === "/trials" ? Response.json(last({ files: 0, bytes: 0 })) : undefined,
    );
    const { job, device } = await known(1);
    await show(<Trial job={job} device={device} hasBackup />);
    expect(shown()).toContain(text("trial.nothing"));
    expect(shown()).not.toContain(text("trial.good"));
  });

  it("names a job on the overview whose files came back wrong", async () => {
    invented({}, ({ path }) =>
      path === "/trials" ? Response.json(last({ failed: 2 })) : undefined,
    );
    await show(<Overview />);
    expect(document.querySelector(".health")?.textContent).toContain(text("health.why.trial"));
  });

  it("offers none where the computer cannot do it, and says why", async () => {
    invented();
    const { job, device } = await known(1);
    await show(<Trial job={job} device={{ ...device, canTry: false }} hasBackup />);
    expect(button(text("check.start"))).toBeUndefined();
    expect(shown()).toContain(text("limits.unsupported"));
  });

  it("waits for the first backup", async () => {
    invented({}, ({ path }) =>
      path === "/trials" ? Response.json({ settings: { every_days: 7 }, jobs: [] }) : undefined,
    );
    const { job, device } = await known(1);
    await show(<Trial job={job} device={device} hasBackup={false} />);
    expect(button(text("check.start"))).toBeUndefined();
    expect(shown()).toContain(text("trial.after_first"));
  });

  it("can be turned off in the settings", async () => {
    invented();
    await show(<TrialPlan />);
    const plan = document.querySelector<HTMLSelectElement>("#trial-plan");
    if (!plan) throw new Error("no setting");
    expect(plan.value).toBe("7");
    act(() => {
      plan.value = "";
      plan.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await settle();
    expect(sent).toEqual([
      { method: "PUT", path: "/trials", header: "1", body: { every_days: null } },
    ]);
    expect(document.querySelector<HTMLSelectElement>("#trial-plan")?.value).toBe("");
  });
});

describe("moving to a new computer", () => {
  const submit = async () => {
    await act(async () => {
      document.querySelector<HTMLFormElement>("form.job-form")?.requestSubmit();
      await Promise.resolve();
    });
    await settle();
  };

  it("proposes the new computer and its folder, and sends just that", async () => {
    invented();
    await show(<MovePage id={2} />);
    await settle();
    expect(shown()).toContain(text("move.safe", { device: "Family laptop" }));
    const other = [...document.querySelectorAll<HTMLInputElement>('input[name="target"]')];
    expect(other.map(({ checked, disabled }) => [checked, disabled])).toEqual([
      [true, false],
      [false, true],
      [false, true],
    ]);
    await submit();
    expect(sent.filter(({ path }) => path.endsWith("/move"))).toEqual([
      {
        method: "POST",
        path: "/devices/2/move",
        header: "1",
        body: {
          to_device: 1,
          jobs: [3],
          folder: { from: "C:/Users/Family", to: "C:/Users/Alex" },
          restore: true,
          request_id: anyId,
        },
      },
    ]);
    expect(parseRoute(at())).toMatchObject({ page: "moved", id: 1 });
  });

  it("keeps the number of an order whose answer never came, and takes a new one after a change", async () => {
    let lost = true;
    invented({}, ({ path }) =>
      path === "/devices/2/move" && lost ? problem(503, "unreachable") : undefined,
    );
    const lose = fetch;
    vi.stubGlobal("fetch", (address: string, init?: RequestInit) =>
      address.endsWith("/move") && lost
        ? lose(address, init).then(() => Promise.reject(new TypeError("offline")))
        : lose(address, init),
    );
    await show(<MovePage id={2} />);
    await settle();
    await submit();
    await submit();
    await click(text("move.files.no"));
    await submit();
    lost = false;
    await submit();
    const ids = sent
      .filter(({ path }) => path.endsWith("/move"))
      .map(({ body }) => requestIdOf(body));
    expect(ids).toHaveLength(4);
    expect(ids[1]).toBe(ids[0]);
    expect(ids[2]).not.toBe(ids[0]);
    expect(ids[3]).toBe(ids[2]);
  });

  it("leaves folder and files alone when told so", async () => {
    invented();
    await show(<MovePage id={2} />);
    await settle();
    await click(text("change"));
    await click(text("move.folder.same"));
    await click(text("move.files.no"));
    await submit();
    expect(sent.at(-1)?.body).toMatchObject({
      to_device: 1,
      jobs: [3],
      folder: null,
      restore: false,
    });
  });

  /** What is in the folder of all people there, each time anew. */
  const people = (answer: () => Response | Promise<Response>) => {
    invented();
    const usual = fetch;
    vi.stubGlobal("fetch", (address: string, init?: RequestInit) =>
      address.includes("/browse") ? Promise.resolve(answer()) : usual(address, init),
    );
  };
  const folders = (...paths: string[]) =>
    Response.json({
      entries: paths.map((path) => ({
        name: path.split("/").at(-1),
        path,
        is_folder: true,
        size: null,
      })),
      more: false,
    });
  const ways = () =>
    [...document.querySelectorAll<HTMLInputElement>('input[name="folder"]')].map(
      ({ checked }) => checked,
    );
  const locked = () => button(text("move.submit"))?.disabled;

  it("chooses no folder by itself when several people are there", async () => {
    people(() => folders("C:/Users/Ann", "C:/Users/Bob"));
    await show(<MovePage id={2} />);
    await settle();
    expect(ways()).toEqual([false, false]);
    expect(locked()).toBe(true);
    expect(shown()).toContain(text("move.missing.choice"));
    expect(shown()).toContain(text("move.folder.unclear", { device: "Office PC" }));
    await click(text("move.folder.same"));
    expect(locked()).toBe(false);
  });

  it("waits for a late answer and never takes back what was chosen meanwhile", async () => {
    let answer: (response: Response) => void = () => undefined;
    people(() => new Promise<Response>((resolve) => (answer = resolve)));
    await show(<MovePage id={2} />);
    await settle();
    expect(locked()).toBe(true);
    expect(shown()).toContain(text("move.missing.looking"));
    await click(text("move.folder.by_hand"));
    await click(text("move.folder.same"));
    answer(folders("C:/Users/Alex"));
    await settle();
    expect(ways()).toEqual([true, false]);
    await submit();
    expect(sent.at(-1)?.body).toMatchObject({ folder: null });
  });

  it("says when it cannot look, chooses nothing and can look again", async () => {
    let broken = true;
    people(() => (broken ? problem(504, "silent") : folders("C:/Users/Alex")));
    await show(<MovePage id={2} />);
    await settle();
    expect(ways()).toEqual([false, false]);
    expect(locked()).toBe(true);
    broken = false;
    await click(text("retry"));
    await settle();
    expect(locked()).toBe(false);
    expect(shown()).toContain(
      text("move.summary.folder", { from: "C:\\Users\\Family", to: "C:\\Users\\Alex" }),
    );
  });

  it("chooses no folder for a computer that is offline", async () => {
    invented();
    const answers = await fetch("/api/v1/devices");
    const known: unknown = await answers.json();
    if (!Array.isArray(known)) throw new Error("no devices");
    invented({}, ({ path }) =>
      path === "/devices"
        ? Response.json(known.map((one: object) => ({ ...one, online: false })))
        : undefined,
    );
    await show(<MovePage id={2} />);
    await settle();
    expect(ways()).toEqual([false, false]);
    expect(locked()).toBe(true);
    expect(button(text("retry"))).toBeUndefined();
  });

  it("looks first whether the jobs are there when no answer comes", async () => {
    let arrives = false;
    const lose = () => {
      invented();
      const usual = fetch;
      vi.stubGlobal("fetch", async (address: string, init?: RequestInit) => {
        if (!address.endsWith("/move")) return usual(address, init);
        if (arrives) await usual(address, init);
        throw new TypeError("connection lost");
      });
    };
    lose();
    await show(<MovePage id={2} />);
    await settle();
    await submit();
    expect(shown()).toContain(text("move.lost.none"));
    expect(locked()).toBe(false);
    clear();
    arrives = true;
    lose();
    await show(<MovePage id={2} />);
    await settle();
    await submit();
    expect(shown()).toContain(text("move.lost.there"));
    expect(button(text("move.submit"))).toBeUndefined();
    await click(text("move.go_on"));
    const route = parseRoute(at());
    expect(route).toMatchObject({ page: "moved", id: 1 });
    expect(route.page === "moved" && route.jobs).toHaveLength(1);
  });

  it("looks for them on the computer they were sent to, whatever is chosen since", async () => {
    invented();
    const all: unknown = await (await fetch("/api/v1/devices")).json();
    if (!Array.isArray(all)) throw new Error("no devices");
    const usual = fetch;
    vi.stubGlobal("fetch", async (address: string, init?: RequestInit) => {
      if (address.endsWith("/devices")) {
        return Response.json(
          all.map((one: { id: number }) => (one.id === 3 ? { ...one, platform: "windows" } : one)),
        );
      }
      const answer = await usual(address, init);
      if (address.endsWith("/move")) throw new TypeError("connection lost");
      return answer;
    });
    const choose = async (index: number) => {
      const target = document.querySelectorAll<HTMLInputElement>('input[name="target"]')[index];
      expect(target?.disabled).toBe(false);
      act(() => {
        target?.click();
      });
      await settle();
      expect(target?.checked).toBe(true);
    };
    await show(<MovePage id={2} />);
    await settle();
    await choose(0);
    await submit();
    expect(sent.at(-1)).toMatchObject({ path: "/devices/2/move", body: { to_device: 1 } });
    expect(shown()).toContain(text("move.lost.there"));
    await choose(1);
    expect(shown()).toContain(text("move.lost.there"));
    expect(button(text("move.submit"))).toBeUndefined();
    await click(text("move.go_on"));
    const route = parseRoute(at());
    expect(route).toMatchObject({ page: "moved", id: 1 });
    expect(route.page === "moved" && route.jobs).toHaveLength(1);
  });

  it("promises only what comes true for each job", async () => {
    invented();
    const answers = await fetch("/api/v1/jobs");
    const known: unknown = await answers.json();
    if (!Array.isArray(known)) throw new Error("no jobs");
    const files = known.map((one: object) => one)[2];
    invented({}, ({ path }) =>
      path === "/jobs"
        ? Response.json([
            files,
            { ...files, id: 90, name: "New one" },
            { ...files, id: 91, name: "Off one", enabled: false },
          ])
        : undefined,
    );
    await show(<MovePage id={2} />);
    await settle();
    const says = (key: "files" | "wait" | "empty" | "now" | "off", jobs: string) =>
      shown().includes(text(`move.summary.${key}`, { jobs }));
    expect(says("files", "Family files")).toBe(true);
    expect(says("wait", "Family files")).toBe(true);
    expect(says("empty", "New one, Off one")).toBe(true);
    expect(says("now", "New one")).toBe(true);
    expect(says("off", "Off one")).toBe(true);
    await click(text("move.files.no"));
    expect(says("now", "Family files, New one")).toBe(true);
    expect(says("files", "Family files")).toBe(false);
  });

  it("does not start without a job", async () => {
    invented();
    await show(<MovePage id={2} />);
    await settle();
    await click("Family files");
    expect(button(text("move.submit"))?.disabled).toBe(true);
    expect(shown()).toContain(text("move.missing.jobs"));
  });

  it.each([
    [422, "move", "error.move"],
    [409, "unsupported", "move.unsupported"],
    [409, "too_many_restores", "error.too_many_restores"],
    [404, "not_found", "error.not_found"],
  ] as const)("stays with everything filled in after a %i", async (status, code, says) => {
    invented({}, ({ path }) => (path.endsWith("/move") ? problem(status, code) : undefined));
    await show(<MovePage id={2} />);
    await settle();
    await submit();
    expect(document.querySelector('form [role="alert"]')?.textContent).toBe(text(says));
    expect(at()).toBe("/");
    expect(button(text("move.submit"))?.disabled).toBe(false);
  });

  it("shows how the files come and when the jobs go on", async () => {
    let now = NOW;
    invented({ clock: () => now });
    await show(<MovePage id={2} />);
    await settle();
    await submit();
    const route = parseRoute(at());
    if (route.page !== "moved") throw new Error("not moved");
    clear();
    const usual = route;
    await show(<MovedPage {...usual} />);
    expect(shown()).toContain(text("moved.running"));
    expect(shown()).toContain(text("moved.off"));
    now += 60;
    clear();
    await show(<MovedPage {...usual} />);
    expect(shown()).toContain(text("moved.done"));
    expect(shown()).toContain(text("moved.on"));
  });

  it("says at the job why it is off, and turns it on when told so", async () => {
    invented({}, ({ path }) => {
      if (path !== "/jobs" || sent.length > 0) return undefined;
      return Response.json([
        {
          id: 1,
          device_id: 1,
          name: "Documents",
          paths: ["D:/Office"],
          excludes: ["*.tmp"],
          enabled: false,
          held: "restore_failed",
          method: "incremental",
          schedules: [],
          // As it is stored: the server only asks for the password when it keeps fewer.
          retention: { keep_last: 10, keep_days: 90 },
        },
      ]);
    });
    await show(<JobPage id={1} />);
    expect(shown()).toContain(text("held.restore_failed"));
    await click(text("held.on"));
    expect(sent.at(-1)).toMatchObject({
      method: "PUT",
      path: "/jobs/1",
      header: "1",
      body: { name: "Documents", enabled: true, excludes: ["*.tmp"] },
    });
    // Not a field of what is sent: the server refuses what it does not know.
    expect(sent.at(-1)?.body).not.toHaveProperty("held");
    expect(shown()).not.toContain(text("held.restore_failed"));
  });

  it("does not call it done when files are missing", async () => {
    invented({}, ({ path }) =>
      path === "/commands/77"
        ? Response.json({
            id: 77,
            result: { result: "restored", files: 5, bytes: 10, failed: 2, kept: 0, warnings: [] },
          })
        : undefined,
    );
    await show(<MovedPage id={1} jobs={[1]} restores={[77]} />);
    expect(shown()).toContain(text("moved.trouble"));
    expect(shown()).not.toContain(text("moved.done"));
  });

  const jobsOf = async (more: object) => {
    invented();
    const answers = await fetch("/api/v1/jobs");
    const known: unknown = await answers.json();
    if (!Array.isArray(known)) throw new Error("no jobs");
    return known.map((one: { id: number }) => (one.id === 1 ? { ...one, ...more } : one));
  };

  it.each([
    ["restore_failed", "moved.trouble"],
    ["restoring", "moved.running"],
  ] as const)("believes a job that is %s when the orders are forgotten", async (held, says) => {
    const jobs = await jobsOf({ enabled: false, held });
    invented({}, ({ path }) =>
      path === "/jobs"
        ? Response.json(jobs)
        : path.startsWith("/commands/")
          ? problem(404, "not_found")
          : undefined,
    );
    await show(<MovedPage id={1} jobs={[1]} restores={[77]} />);
    expect(shown()).toContain(text(says));
    expect(shown()).not.toContain(text("moved.done"));
    expect(shown().includes(text("moved.next.jobs"))).toBe(held === "restore_failed");
  });

  it("tells how many files were there already", async () => {
    invented({}, ({ path }) =>
      path === "/commands/77"
        ? Response.json({
            id: 77,
            result: { result: "restored", files: 0, bytes: 0, failed: 0, kept: 12, warnings: [] },
          })
        : undefined,
    );
    await show(<MovedPage id={1} jobs={[1]} restores={[77]} />);
    expect(shown()).toContain(`${text("restore.kept")}: 12`);
    expect(shown()).toContain(text("moved.kept"));
  });

  it("offers no backup and no switch while the files of a move come", async () => {
    const jobs = await jobsOf({ enabled: false, held: "restoring" });
    const restore = {
      id: 9,
      snapshot_id: 343,
      job_name: "Documents",
      snapshot_at: NOW - 90_000,
      device_id: 1,
      device_name: "Office PC",
      ordered_at: NOW - 60,
      state: "running",
      kept: 0,
      progress: null,
    };
    const waiting = () => {
      invented({}, ({ path }) =>
        path === "/jobs"
          ? Response.json(jobs)
          : path === "/restores"
            ? Response.json([restore])
            : undefined,
      );
    };
    waiting();
    await show(<JobPage id={1} />);
    expect(button(text("held.on"))).toBeUndefined();
    expect(button(text("run.start"))).toBeUndefined();
    expect(document.querySelector('.banner a[href="/restores/9"]')).not.toBeNull();
    clear();
    waiting();
    await show(<Overview />);
    const row = [...document.querySelectorAll(".start-run")].filter((one) =>
      one.textContent.includes(text("moved.off")),
    );
    expect(row).toHaveLength(1);
    expect(row[0]?.querySelector("button")).toBeNull();
    clear();
    waiting();
    await show(<EditJob id={1} />);
    expect(shown()).toContain(text("job.turns_on"));
  });

  it("compares folders as the server does", () => {
    const one = [{ paths: ["C:/users/ANN/Documents"] }];
    expect(concerns(one, "C:/Users/Ann", "windows")).toBe(true);
    expect(concerns([{ paths: ["C:/Users"] }], "C:/Users/Ann", "windows")).toBe(true);
    expect(concerns([{ paths: ["C:/Users/Anna"] }], "C:/Users/Ann", "windows")).toBe(false);
    expect(concerns([{ paths: ["/home/ANN"] }], "/home/ann", "linux")).toBe(false);
    expect(concerns([{ paths: ["/"] }], "/home/ann", "linux")).toBe(true);
    expect(isAboveHomes([{ paths: ["C:/Users"] }], "windows")).toBe(true);
    expect(isAboveHomes([{ paths: ["/home"] }], "linux")).toBe(true);
    expect(isAboveHomes(one, "windows")).toBe(false);
  });

  it("finds the folder of the person", () => {
    const job = (...paths: string[]) => ({ paths });
    const entry = (path: string): BrowseEntry => ({
      name: path.split("/").at(-1) ?? "",
      path,
      isFolder: true,
      size: null,
    });
    expect(homeOf([job("D:/A", "C:/Users/Ann/Documents"), job("C:/Users/Ann")], "windows")).toBe(
      "C:/Users/Ann",
    );
    expect(homeOf([job("/srv/data")], "linux")).toBeNull();
    const there = (...paths: string[]) => paths.map(entry);
    const from = "C:/Users/Ann";
    expect(homeThere(from, there("C:/Users/Public", "C:/Users/Bob"), "windows")).toBe(
      "C:/Users/Bob",
    );
    expect(homeThere(from, there("C:/Users/ann", "C:/Users/Bob"), "windows")).toBe(from);
    expect(homeThere(from, there("C:/Users/Bob", "C:/Users/Cem"), "windows")).toBeNull();
  });
});
