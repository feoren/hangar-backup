import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AddDevice, browserSystem, installLine, SETUP_FILE } from "./AddDevice";
import { linesOf, withUsual } from "./leaveOut";
import { EditJob, NewJob } from "./JobForm";
import { Overview } from "./Overview";
import { bytes, share } from "./format";
import { dayName } from "./days";
import { RestorePage } from "./RestorePage";
import { History, RunPage } from "./Runs";
import { SnapshotPage } from "./SnapshotPage";
import { StatisticsPage } from "./StatisticsPage";
import {
  clear,
  click,
  DEVICE,
  EMPTY_OVERVIEW,
  problem,
  RUN,
  sent,
  serve,
  settle,
  show,
  shown,
  type,
  pick,
} from "./testing";
import { language, text } from "./text";

const JOB = {
  id: 3,
  device_id: 1,
  name: "Documents",
  paths: ["C:/Users/me"],
  excludes: [],
  enabled: true,
  method: "incremental",
  schedules: [],
  retention: { keep_last: null, keep_days: null },
};

const NO_STORAGE = { days: [], jobs: [] };

beforeEach(() => {
  history.replaceState(null, "", "/");
});
afterEach(clear);

it("starts a backup from the overview and says that it waits", async () => {
  serve(({ path }) => {
    if (path === "/devices") return Response.json([{ ...DEVICE, online: false }]);
    if (path === "/jobs") return Response.json([JOB]);
    if (path === "/overview") return Response.json({ ...EMPTY_OVERVIEW, latest: [RUN] });
    return path === "/jobs/3/run" ? Response.json({ id: 9, result: null }) : undefined;
  });
  await show(<Overview />);
  expect(shown()).toContain(text("state.warnings"));
  await click(text("run.start"));
  expect(sent).toEqual([
    { method: "POST", path: "/jobs/3/run", header: "1", body: { kind: "incremental" } },
  ]);
  expect(shown()).toContain(text("run.waits"));
});

it("shows an order given elsewhere, and withdrawing it is no refusal", async () => {
  let waiting: object[] = [{ command_id: 9, job_id: 3, kind: "full", taken: true }];
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/jobs") return Response.json([JOB]);
    if (path === "/overview") return Response.json({ ...EMPTY_OVERVIEW, waiting });
    if (path === "/commands/9/cancel") waiting = [];
    return undefined;
  });
  await show(<Overview />);
  expect(shown()).toContain(text("run.queued"));
  expect(shown()).not.toContain(text("run.start"));
  await click(text("cancel"));
  expect(sent.map(({ path }) => path)).toEqual(["/commands/9/cancel"]);
  expect(shown()).toContain(text("run.start"));
  expect(shown()).not.toContain(text("run.refused"));
});

it("counts a deleted backup as none", async () => {
  const startedAt = Math.floor(Date.now() / 1000);
  const past = { id: 7, job_id: 3, kind: "full", state: "succeeded", started_at: startedAt };
  const latest = { ...RUN, state: "succeeded", restorable: false };
  const history = [{ ...past, restorable: false, files_skipped: 0 }];
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/jobs") return Response.json([JOB]);
    return path === "/overview"
      ? Response.json({ ...EMPTY_OVERVIEW, latest: [latest], history })
      : undefined;
  });
  await show(<Overview />);
  expect(shown()).toContain(text("state.removed"));
  expect(shown()).not.toContain(text("state.succeeded"));
  const strip = document.querySelector(".strip")?.getAttribute("aria-label");
  expect(strip).toBe(text("strip", { days: "0", all: "30" }));
});

it("says that it asks again after an error", async () => {
  let answer = () => Promise.resolve(Response.json({ code: "silent" }, { status: 504 }));
  serve(() => undefined);
  vi.stubGlobal("fetch", () => answer());
  await show(<NewJob deviceId={1} />);
  expect(shown()).toContain(text("error.silent"));
  answer = () => new Promise(() => undefined);
  await click(text("retry"));
  expect(shown()).not.toContain(text("error.silent"));
  expect(shown()).toContain(text("loading"));
});

it("leads back to a restore from the history", async () => {
  const entry = {
    id: 11,
    snapshot_id: 7,
    job_name: "Documents",
    snapshot_at: 1_700_000_000,
    device_id: 1,
    device_name: "Laptop",
    ordered_at: 1_700_000_100,
    state: "warnings",
    kept: 3,
  };
  serve(({ path }) => Response.json(path === "/restores" ? [entry] : []));
  await show(<History />);
  expect(document.querySelector('a[href="/restores/11"]')).not.toBeNull();
  expect(shown()).toContain(text("state.warnings"));
  expect(shown()).toContain(`${text("restore.kept")}: 3`);
});

it("warns when an invite names only this computer", async () => {
  let invite = "https://localhost:8480/invite#x.y";
  serve(({ path }) =>
    path === "/enrollments" ? Response.json({ invite, expires_at: 1_700_000_000 }) : undefined,
  );
  const dialog = <AddDevice known={[]} close={() => undefined} reload={() => Promise.resolve()} />;
  await show(dialog);
  expect(shown()).toContain(`hangar-backup-agent install "${invite}"`);
  expect(shown()).toContain(text("invite.local"));
  clear();
  invite = "https://localhost.example.org/invite#x.y";
  await show(dialog);
  expect(shown()).toContain(invite);
  expect(shown()).not.toContain(text("invite.local"));
});

describe("adds a computer in one step", () => {
  const address = "https://192.168.1.5:8480";
  const enrollment = `${address}/invite#ab12.cd-34`;
  let downloads: object | undefined;
  beforeEach(() => {
    downloads = { targets: ["windows-x86_64", "linux-x86_64", "linux-aarch64"], pin: null };
    serve(({ path }) => {
      if (path === "/enrollments")
        return Response.json({ invite: enrollment, expires_at: 1_700_000_000 });
      if (path === "/downloads") return downloads && Response.json(downloads);
      if (path === "/installers/windows-x86_64") return new Response("MZ");
      return undefined;
    });
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });
  const dialog = <AddDevice known={[]} close={() => undefined} reload={() => Promise.resolve()} />;
  const systems = () =>
    [...document.querySelectorAll(".systems button")].map((button) => button.textContent);
  const line = (check: string) =>
    `cd "$(mktemp -d)" && curl -fsSL${check} -o hangar-backup-agent "${address}/downloads/hangar-backup-agent-linux-` +
    `$(uname -m | sed s/arm64/aarch64/)" && chmod +x hangar-backup-agent && echo "${enrollment}" | ` +
    `sudo ./hangar-backup-agent install -`;

  it("offers only the systems the server has the agent of", async () => {
    await show(dialog);
    expect(systems()).toEqual([text("system.windows"), text("system.linux")]);
    await click(text("system.windows"));
    expect(shown()).toContain(text("install.download"));
    // One processor only: no second button.
    expect(shown()).not.toContain(text("install.arm"));
  });

  it("gives Linux one line, with the pin when the server has a certificate of its own", async () => {
    await show(dialog);
    await click(text("system.linux"));
    expect(document.querySelector(".setup .command")?.textContent).toBe(line(""));
    expect(shown()).not.toContain(text("install.only.x86_64"));
    clear();
    downloads = { targets: ["linux-x86_64"], pin: "sha256//AbC+/9=" };
    await show(dialog);
    expect(document.querySelector(".setup .command")?.textContent).toBe(
      line(' -k --pinnedpubkey "sha256//AbC+/9="'),
    );
    expect(shown()).toContain(text("install.only.x86_64"));
  });

  it("shows no line for a pin a shell could read as more than text", () => {
    expect(installLine("linux", enrollment, 'sha256//x"; rm -rf ~; "')).toBeNull();
    expect(installLine("macos", `${enrollment}$(id)`, null)).toBeNull();
    expect(installLine("macos", enrollment, null)).toContain("hangar-backup-agent-macos-");
  });

  it("chooses the browser's system only when it is plain", () => {
    expect(browserSystem("Mozilla/5.0 (Windows NT 10.0; Win64; x64)", 0)).toBe("windows");
    expect(browserSystem("Mozilla/5.0 (X11; Linux x86_64)", 0)).toBe("linux");
    expect(browserSystem("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", 0)).toBe("macos");
    expect(browserSystem("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)", 5)).toBeNull();
    expect(browserSystem("Mozilla/5.0 (Linux; Android 14)", 5)).toBeNull();
  });

  it("asks for the Windows setup with the invite and saves it", async () => {
    // Saving goes nowhere here: following the link would leave the page of the tests.
    const saved = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:setup");
    const freed = vi.spyOn(URL, "revokeObjectURL").mockReturnValue();
    const names: string[] = [];
    vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (
      this: HTMLAnchorElement,
    ) {
      names.push(this.download);
    });
    vi.useFakeTimers({ toFake: ["setTimeout"], shouldAdvanceTime: true });
    await show(dialog);
    await click(text("system.windows"));
    await click(text("install.download"));
    expect(sent.filter(({ path }) => path.startsWith("/installers"))).toEqual([
      {
        method: "POST",
        path: "/installers/windows-x86_64",
        header: "1",
        body: { invite: enrollment },
      },
    ]);
    expect(saved).toHaveBeenCalledOnce();
    expect(names).toEqual([SETUP_FILE]);
    expect(shown()).toContain(text("install.saved", { file: SETUP_FILE }));
    vi.advanceTimersByTime(1000);
    expect(freed).toHaveBeenCalledWith("blob:setup");
  });

  it("says what went wrong with the download", async () => {
    serve(({ path }) => {
      if (path === "/enrollments")
        return Response.json({ invite: enrollment, expires_at: 1_700_000_000 });
      if (path === "/downloads") return Response.json({ targets: ["windows-x86_64"], pin: null });
      return path.startsWith("/installers") ? problem(422, "invite") : undefined;
    });
    await show(dialog);
    await click(text("install.download"));
    expect(document.querySelector('[role="alert"]')?.textContent).toBe(text("error.invite"));
  });

  it("names the only system and says how the others get the agent", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue(
      "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
    );
    downloads = { targets: ["linux-x86_64"], pin: null };
    await show(dialog);
    expect(systems()).toEqual([text("system.linux")]);
    expect(document.querySelector(".setup .command")?.textContent).toBe(line(""));
    const others = new Intl.ListFormat(language, { type: "conjunction" }).format([
      text("system.windows"),
      text("system.macos"),
    ]);
    expect(shown()).toContain(text("install.missing", { systems: others }));
    expect(document.querySelector(".manual .command")?.textContent).toBe(
      `hangar-backup-agent install "${enrollment}"`,
    );
  });

  it("keeps the command alone when the server has no agents", async () => {
    downloads = { targets: [], pin: null };
    await show(dialog);
    expect(systems()).toEqual([]);
    expect(shown()).not.toContain(text("install.download"));
    expect(shown()).toContain(`hangar-backup-agent install "${enrollment}"`);
    clear();
    downloads = undefined;
    await show(dialog);
    expect(shown()).toContain(`hangar-backup-agent install "${enrollment}"`);
  });
});

it("makes a job of folders chosen on the device", async () => {
  serve(({ path, body }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/devices/1/jobs") return Response.json(JOB);
    if (!path.startsWith("/devices/1/browse")) return undefined;
    const entry = (path: string, name: string) => ({ path, name, is_folder: true, size: null });
    const top = JSON.stringify(body) === '{"path":null}';
    return Response.json({
      entries: top ? [entry("C:", "C:")] : [entry("C:/Users", "Users")],
      more: false,
    });
  });
  await show(<NewJob deviceId={1} />);
  const name = () =>
    document.querySelector<HTMLInputElement>('.step input:not([type="radio"], [type="time"])');
  await click(text("job.paths.choose"));
  await click("C:\\");
  document.querySelector<HTMLInputElement>(".listing input")?.click();
  // What no list shows can be typed, and what is in a chosen folder is chosen already.
  for (const [typed, count] of [
    ["\\\\nas\\share\\", "2"],
    ["C:\\Users\\me", "2"],
  ] as const) {
    const input = document.querySelector<HTMLInputElement>("dialog .inline input");
    if (input) type(input, typed);
    await click(text("picker.add"));
    expect(shown()).toContain(text("picker.take", { count }));
  }
  await click(text("picker.take", { count: "2" }));
  expect(shown()).toContain("C:\\Users");
  // The name follows the first folder until one of its own is typed.
  expect(name()?.value).toBe("Users");
  const field = name();
  if (field) type(field, " Documents ");
  await click(text("job.create"));
  expect(sent.at(-1)).toMatchObject({
    path: "/devices/1/jobs",
    body: {
      name: "Documents",
      enabled: true,
      method: "incremental",
      paths: ["C:/Users", "//nas/share"],
      excludes: linesOf(withUsual("", "windows")),
      schedules: [
        { kind: "incremental", weekdays: [0, 1, 2, 3, 4, 5], minute: 720 },
        { kind: "full", weekdays: [6], minute: 720 },
      ],
      retention: { keep_last: 10, keep_days: 90 },
    },
  });
  expect(location.pathname).toBe("/jobs/3");
});

it("changes when a job runs and what stays", async () => {
  const schedules = [{ kind: "incremental", weekdays: [0, 1], minute: 605 }];
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    return path === "/jobs" ? Response.json([{ ...JOB, schedules }]) : undefined;
  });
  await show(<EditJob id={3} />);
  const save = () => document.querySelector<HTMLButtonElement>("form [type=submit]");
  const days = () => [...document.querySelectorAll<HTMLInputElement>(".days input")];
  const time = () => document.querySelector<HTMLInputElement>("[type=time]");
  expect(time()?.value).toBe("10:05");
  expect(days().map((day) => day.checked)).toEqual([true, true, ...Array<boolean>(5).fill(false)]);
  expect(shown()).toContain(text("schedule.no_full"));
  for (const day of [0, 1]) act(() => days()[day]?.click());
  expect(shown()).toContain(text("schedule.no_day"));
  expect(save()?.disabled).toBe(true);
  for (const day of [6, 2]) act(() => days()[day]?.click());
  const input = time();
  if (input) type(input, "23:59");
  // The job keeps its method: the other one is not even offered.
  expect(shown()).not.toContain(text("kind.differential"));
  // The first button stands under the full backups.
  await click(text("schedule.add"));
  expect(shown()).not.toContain(text("schedule.no_full"));
  const [last, age] = document.querySelectorAll<HTMLInputElement>("[type=number]");
  if (last) type(last, "7");
  if (age) type(age, "30");
  if (age) type(age, "");
  await click(text("save"));
  expect(sent.at(-1)).toMatchObject({
    path: "/jobs/3",
    body: {
      enabled: true,
      schedules: [
        { kind: "incremental", weekdays: [2, 6], minute: 1439 },
        { kind: "full", weekdays: [6], minute: 720 },
      ],
      retention: { keep_last: 7, keep_days: null },
    },
  });
});

it("makes either incremental or differential backups between the full ones", async () => {
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    return path === "/jobs" ? Response.json([]) : undefined;
  });
  await show(<NewJob deviceId={1} />);
  const headings = () => [...document.querySelectorAll(".times h3")].map((h3) => h3.textContent);
  // Every day is the plan of a new job; its own times show the kinds by name.
  expect(headings()).toEqual([]);
  await click(text("plan.custom"));
  expect(headings()).toEqual([text("kind.full"), text("kind.incremental")]);
  await click(text("kind.differential"));
  expect(headings()).toEqual([text("kind.full"), text("kind.differential")]);
  expect(document.querySelectorAll(".schedule").length).toBe(2);
});

it("keeps the time of each row when another one is removed", async () => {
  const times = [600, 700].map((minute) => ({ kind: "full", weekdays: [0], minute }));
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    return path === "/jobs" ? Response.json([{ ...JOB, schedules: times }]) : undefined;
  });
  await show(<EditJob id={3} />);
  const typed = () =>
    [...document.querySelectorAll<HTMLInputElement>("[type=time]")].map(({ value }) => value);
  act(() => document.querySelector<HTMLButtonElement>(".schedule button")?.click());
  expect(typed()).toEqual(["11:40"]);
  await click(text("schedule.add"));
  expect(typed()).toEqual(["11:40", "12:00"]);
});

it("leads to the damaged backup that keeps the server from freeing space", async () => {
  let blocked: object | null = { snapshot_id: 7 };
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/jobs") return Response.json([JOB]);
    return path === "/overview"
      ? Response.json({ ...EMPTY_OVERVIEW, sweep_blocked: blocked })
      : undefined;
  });
  await show(<Overview />);
  expect(shown()).toContain(text("storage.blocked"));
  expect(document.querySelector('.notice a[href="/runs/7"]')).not.toBeNull();
  clear();
  blocked = { snapshot_id: null };
  await show(<Overview />);
  expect(shown()).toContain(text("storage.stuck"));
});

it("deletes no old backups after a repair until somebody has looked", async () => {
  let held = true;
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/jobs") return Response.json([JOB]);
    if (path === "/retention/resume") held = false;
    return path === "/overview"
      ? Response.json({ ...EMPTY_OVERVIEW, retention_held: held })
      : undefined;
  });
  await show(<Overview />);
  expect(shown()).toContain(text("retention.held"));
  await click(text("retention.resume"));
  expect(sent.map(({ path }) => path)).toEqual(["/retention/resume"]);
  expect(shown()).not.toContain(text("retention.held"));
});

const BACKUP =
  (entries: object[]) =>
  ({ path }: { path: string }) => {
    if (path === "/runs/7") return Response.json(RUN);
    if (path.startsWith("/runs?")) return Response.json([RUN]);
    if (path === "/devices") {
      return Response.json([DEVICE, { ...DEVICE, id: 2, name: "Server", platform: "linux" }]);
    }
    if (path.startsWith("/snapshots/7/entries")) return Response.json({ entries, next: null });
    return path === "/snapshots/7/restore" ? Response.json({ id: 11, result: null }) : undefined;
  };

const entry = (name: string, type: string, size: number | null) => ({
  path: `C:/Users/me/${name}`,
  name,
  type,
  size,
  modified_ns: 0,
});

const submit = () => document.querySelector<HTMLButtonElement>("dialog [type=submit]");

it("restores safely by default and says what overwriting means first", async () => {
  serve(BACKUP([entry("me", "directory", null)]));
  await show(<SnapshotPage id={7} path={null} />);
  await click(text("restore.all"));
  // Back to where it was, and nothing that is there is touched.
  expect(submit()?.disabled).toBe(false);
  expect(shown()).toContain(text("restore.plan.original.keep", { device: "Laptop" }));
  expect(shown()).not.toContain(text("restore.overwrite.lost"));
  await click(text("restore.overwrite"));
  expect(shown()).toContain(text("restore.overwrite.lost"));
  await click(text("restore.submit.overwrite"));
  expect(sent[0]?.body).toEqual({
    device_id: 1,
    paths: [],
    target: { type: "original" },
    existing: "overwrite",
  });
  expect(location.pathname).toBe("/restores/11");
});

it("starts the restore dialog at its first question, not at the download", async () => {
  const backup = BACKUP([entry("report.pdf", "file", 10)]);
  const open = async () => {
    await show(<SnapshotPage id={7} path={null} />);
    await pick("report.pdf");
    act(() => {
      document.querySelector<HTMLButtonElement>(".chosen-bar button:last-child")?.click();
    });
    await settle();
    expect(document.querySelector("dialog a[download]")).not.toBeNull();
  };
  // With several computers the first question is which one.
  serve(backup);
  await open();
  expect(document.activeElement?.id).toBe("restore-device");
  clear();
  serve(({ path }) => (path === "/devices" ? Response.json([DEVICE]) : backup({ path })));
  await open();
  expect(document.activeElement?.getAttribute("name")).toBe("where");
});

it("restores to another folder only once there is one", async () => {
  serve(BACKUP([entry("me", "directory", null)]));
  await show(<SnapshotPage id={7} path={null} />);
  await click(text("restore.all"));
  await click(text("restore.other_folder"));
  expect(submit()?.disabled).toBe(true);
  expect(shown()).toContain(text("restore.plan.pick"));
});

it("sums up what is chosen and restores just that", async () => {
  const entries = [
    entry("a.txt", "file", 1000),
    entry("b.txt", "file", 2000),
    entry("x", "directory", null),
  ];
  serve(BACKUP(entries));
  await show(<SnapshotPage id={7} path="C:/Users/me" />);
  expect(document.querySelector(".chosen-bar")).toBeNull();
  await pick("a.txt");
  expect(shown()).toContain(text("browse.chosen", { count: "1" }));
  expect(shown()).toContain(text("browse.files.count", { count: "1", size: bytes(1000) }));
  await click(text("browse.all"));
  expect(shown()).toContain(text("browse.chosen", { count: "3" }));
  expect(shown()).toContain(text("browse.folders.count", { count: "1" }));
  await click(text("browse.all"));
  expect(document.querySelector(".chosen-bar")).toBeNull();
  await pick("b.txt");
  // One file: it can simply be downloaded as well.
  const bar = [...document.querySelectorAll<HTMLButtonElement>(".chosen-bar button")];
  act(() => {
    bar.at(-1)?.click();
  });
  await settle();
  const download = document.querySelector(".restore-what a[download]");
  expect(download?.textContent).toBe(text("restore.just_download.link"));
  // One sentence, the word to tap inside it.
  expect(download?.parentElement?.textContent).toBe(
    text("restore.just_download").replace("{link}", text("restore.just_download.link")),
  );
  act(() => {
    submit()?.click();
  });
  await settle();
  expect(sent[0]?.body).toMatchObject({ paths: ["C:/Users/me/b.txt"], existing: "keep" });
});

/** Typing rests a moment before the search goes out. */
const afterTyping = () =>
  act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 350));
  });

const searched: string[] = [];

/** A search that finds nothing in the first part of the backup and a report in the second. */
const SEARCH = ({ path }: { path: string }) => {
  if (!path.startsWith("/snapshots/7/search"))
    return BACKUP([{ ...entry("me", "directory", null), path: "C:/Users/me" }])({ path });
  searched.push(path);
  const query = new URLSearchParams(path.split("?")[1]);
  if (query.get("q") === "x") return problem(422, "query");
  const report = { ...entry("report.pdf", "file", 5), path: "C:/Users/me/work/report.pdf" };
  if (query.get("after") === null) return Response.json({ entries: [], next: "C:/Users/me/a" });
  if (query.get("after") === "C:/Users/me/a") {
    return Response.json({ entries: [report], next: "C:/Users/me/b" });
  }
  const notes = { ...entry("report notes.txt", "file", 7), path: "C:/Users/me/z/report notes.txt" };
  return Response.json({ entries: [notes], next: null });
};

it("searches the whole backup and leads to what it finds", async () => {
  searched.length = 0;
  serve(SEARCH);
  await show(<SnapshotPage id={7} path={null} />);
  const search = document.querySelector<HTMLInputElement>("input[type=search]");
  if (!search) throw new Error("no search");
  type(search, "rep");
  type(search, "report ");
  await afterTyping();
  await settle();
  // Only what rested goes out, and a part without a match is no end.
  expect(searched.map((path) => new URLSearchParams(path.split("?")[1]).get("q"))).toEqual([
    "report",
    "report",
  ]);
  expect(document.querySelectorAll(".entry").length).toBe(1);
  expect(shown()).toContain(text("browse.search.found", { count: "1" }));
  expect(shown()).toContain(bytes(5));
  const place = document.querySelector<HTMLAnchorElement>(".entry-place");
  expect(place?.getAttribute("href")).toBe(
    `/backups/7?path=${encodeURIComponent("C:/Users/me/work")}`,
  );
  // Short, from the folder the backup starts with; the whole path on demand.
  expect(place?.textContent).toBe("me\\work");
  expect(place?.getAttribute("title")).toBe("C:\\Users\\me\\work");
  await pick("report.pdf");
  expect(shown()).toContain(text("browse.chosen", { count: "1" }));
  await click(text("browse.search.more"));
  expect(document.querySelectorAll(".entry").length).toBe(2);
  expect(document.querySelector(".more")).toBeNull();
});

it("searches only the open folder when asked, and says what a search needs", async () => {
  searched.length = 0;
  serve(SEARCH);
  await show(<SnapshotPage id={7} path="C:/Users/me" />);
  await click(text("browse.search.here"));
  const search = document.querySelector<HTMLInputElement>("input[type=search]");
  if (!search) throw new Error("no search");
  type(search, "report");
  await afterTyping();
  await settle();
  expect(new URLSearchParams(searched[0]?.split("?")[1]).get("path")).toBe("C:/Users/me");
  type(search, "x");
  await afterTyping();
  await settle();
  expect(shown()).toContain(text("error.query"));
  type(search, "");
  await afterTyping();
  await settle();
  // Without a search, the folder again.
  expect(document.querySelectorAll(".entry").length).toBe(1);
  expect(document.querySelector(".entry-place")).toBeNull();
}, 60_000);

it("keeps both only where the computer can", async () => {
  serve(BACKUP([entry("me", "directory", null)]));
  await show(<SnapshotPage id={7} path={null} />);
  await click(text("restore.all"));
  expect(shown()).not.toContain(text("restore.keep_both"));
  clear();
  serve(({ path }) =>
    path === "/devices"
      ? Response.json([{ ...DEVICE, can_keep_both: true }])
      : BACKUP([entry("me", "directory", null)])({ path }),
  );
  await show(<SnapshotPage id={7} path={null} />);
  await click(text("restore.all"));
  // Keeping is still where it starts.
  expect(
    document.querySelector<HTMLInputElement>("input[name=existing]:checked")?.parentElement
      ?.textContent,
  ).toContain(text("restore.keep"));
  await click(text("restore.keep_both"));
  expect(shown()).toContain(`(${text("restore.copy_label")} `);
  expect(shown()).not.toContain(text("restore.overwrite.lost"));
  act(() => {
    submit()?.click();
  });
  await settle();
  expect(sent[0]?.body).toMatchObject({
    existing: "keep_both",
    copy_label: text("restore.copy_label"),
    // Taken from 0: in UTC a bare minus gives -0, which is not the 0 that is sent.
    offset_minutes: 0 - new Date().getTimezoneOffset(),
  });
});

it("names every copy in a way the server takes", async () => {
  const { LANGUAGES, loadTranslation } = await import("./i18n");
  for (const language of LANGUAGES) {
    const { messages } = await loadTranslation(language);
    expect(messages["restore.copy_label"], language).toMatch(
      /^[\p{L}\p{N}](?:[\p{L}\p{N} -]{0,22}[\p{L}\p{N}])?$/u,
    );
  }
});

it("says when a folder is not in another backup", async () => {
  serve(({ path }) => {
    if (path.includes("path=")) return problem(404, "not_found");
    return BACKUP([entry("me", "directory", null)])({ path });
  });
  await show(<SnapshotPage id={7} path="C:/Users/me/gone" />);
  expect(shown()).toContain(text("browse.missing"));
  expect(document.querySelector('a[href="/backups/7"]')).not.toBeNull();
});

it("shows failed files before restored ones", async () => {
  const warnings = [{ path: "C:/x/lost.txt", message: "disk full" }];
  let result: object = { result: "restored", files: 5, bytes: 9, kept: 1, failed: 1, warnings };
  serve(() => Response.json({ id: 11, result }));
  await show(<RestorePage id={11} />);
  expect(shown()).toContain(text("restore.some_failed", { count: "1" }));
  expect(shown()).not.toContain(text("restore.done"));
  // As it is written on that computer, not as the agent sends it.
  expect(shown()).toContain("C:\\x\\lost.txt");
  expect(shown().indexOf("lost.txt")).toBeLessThan(shown().indexOf(text("restore.files")));
  clear();
  result = { result: "restored", files: 5, bytes: 9, kept: 1, failed: 0, warnings: [] };
  await show(<RestorePage id={11} />);
  expect(shown()).toContain(text("restore.done.kept"));
  clear();
  result = { result: "failed", message: "the server is gone", warnings };
  await show(<RestorePage id={11} />);
  expect(shown()).toContain(text("restore.failed"));
  expect(shown()).toContain("the server is gone");
  expect(shown()).toContain("lost.txt");
});

it("names the files a backup misses, and how many more there are", async () => {
  serve(({ path }) =>
    path === "/check" ? undefined : Response.json(path === "/devices" ? [DEVICE] : RUN),
  );
  await show(<RunPage id={7} />);
  expect(shown()).toContain("C:\\Users\\me\\open.pst");
  expect(shown()).toContain(text("warnings.more", { count: "2" }));
});

it("says on the overview that the server's disk is full", async () => {
  let free = 10 * 1024 ** 2;
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/jobs") return Response.json([JOB]);
    return path === "/overview"
      ? Response.json({ ...EMPTY_OVERVIEW, free_bytes: free })
      : undefined;
  });
  await show(<Overview />);
  expect(shown()).toContain(text("health.disk_full"));
  clear();
  free = 5 * 1024 ** 3;
  await show(<Overview />);
  expect(shown()).not.toContain(text("health.disk_full"));
});

it("shows what the last days brought, also as a table", async () => {
  // Noon by this clock: a change of summer time in the period cannot move the day counts.
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date(2026, 4, 15, 12));
  const today = Math.floor((Date.now() - new Date().getTimezoneOffset() * 60_000) / 86_400_000);
  const day = { day: today, device_id: 1, succeeded: 2, warnings: 1, failed: 1 };
  const asked: string[] = [];
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/jobs") return Response.json([JOB]);
    if (path.startsWith("/statistics/storage")) return Response.json(NO_STORAGE);
    if (path.startsWith("/statistics")) {
      asked.push(path);
      return Response.json([{ ...day, bytes_uploaded: 1500 }]);
    }
    return path === "/overview"
      ? Response.json({ ...EMPTY_OVERVIEW, source_bytes: 1000, stored_bytes: 250, free_bytes: 750 })
      : undefined;
  });
  await show(<StatisticsPage />);
  // Two of four are complete, one has gaps; a quarter of the size.
  expect(shown()).toContain(text("stat.success.gaps", { good: "2", all: "4", gaps: "1" }));
  expect(shown().match(/50\s?%/g)?.length).toBe(1);
  expect(shown().match(/75\s?%/g)?.length).toBe(1);
  // The new data and the results, one column a day each.
  expect(document.querySelectorAll(".column").length).toBe(2 * 30);
  expect(document.querySelectorAll(".data tbody tr").length).toBe(2);
  // Twice the period and a day: the first half is what the charts compare with. Across a change to
  // or from summer time there is one question for each offset; the one of the oldest day is longest.
  const longest = () => Math.max(...asked.map((path) => Number(/days=(\d+)/.exec(path)?.[1])));
  expect(longest()).toBe(61);
  asked.length = 0;
  await click(text("chart.days", { count: "7" }));
  expect(document.querySelectorAll(".column").length).toBe(2 * 7);
  expect(longest()).toBe(15);
});

it("compares the period with the one before it", async () => {
  const today = Math.floor((Date.now() - new Date().getTimezoneOffset() * 60_000) / 86_400_000);
  const day = { device_id: 1, succeeded: 1, warnings: 0, failed: 0 };
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/jobs") return Response.json([JOB]);
    if (path.startsWith("/statistics/storage")) return Response.json(NO_STORAGE);
    if (path.startsWith("/statistics")) {
      return Response.json([
        { ...day, day: today, bytes_uploaded: 1500 },
        { ...day, day: today - 30, bytes_uploaded: 1000 },
      ]);
    }
    return path === "/overview" ? Response.json(EMPTY_OVERVIEW) : undefined;
  });
  await show(<StatisticsPage />);
  // Half as much again of new data, as many backups, and the day before stays out of the figures.
  expect(shown()).toContain(text("chart.more", { share: share(0.5), count: "30" }));
  expect(shown()).toContain(text("chart.same", { count: "30" }));
  expect(shown()).toContain(text("chart.before", { count: "30" }));
  expect(shown()).toContain(text("stat.success.hint", { good: "1", all: "1" }));
  // Behind the bar of today stands the one of the same day a period earlier.
  expect(document.querySelectorAll(".behind").length).toBe(1);
  // The table names the day before as well, beside the day itself.
  const table = document.querySelector(".data table");
  const heads = [...(table?.querySelectorAll("th") ?? [])].map((cell) => cell.textContent);
  expect(heads).toEqual([
    text("chart.day"),
    text("stats.uploaded"),
    text("chart.before", { count: "30" }),
  ]);
  const cells = [...(table?.querySelectorAll("tbody td") ?? [])].map((cell) => cell.textContent);
  expect(cells.slice(1)).toEqual([bytes(1500), bytes(1000)]);
});

it("names the jobs to look at first, also while another one runs", async () => {
  const jobs = [JOB, { ...JOB, id: 4, name: "Photos" }, { ...JOB, id: 5, name: "Music" }];
  const state = () => document.querySelector<HTMLElement>(".health")?.dataset["state"];
  const running = { ...RUN, id: 8, job_id: 4, state: "running", finished_at: null };
  let latest = [RUN, { ...RUN, id: 6, job_id: 5, state: "succeeded" }];
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/jobs") return Response.json(jobs);
    return path === "/overview"
      ? Response.json({ ...EMPTY_OVERVIEW, latest, running: [running] })
      : undefined;
  });
  await show(<Overview />);
  expect(state()).toBe("look");
  const links = [...document.querySelectorAll(".health a")];
  expect(links.map((link) => link.getAttribute("href"))).toEqual(["/jobs/3", "/runs/7"]);
  clear();
  latest = latest.map((run) => ({ ...run, state: "succeeded" }));
  await show(<Overview />);
  expect(state()).toBe("running");
});

it("goes by the server's clock, not the browser's, for a backup that is missing", async () => {
  // Backed up an hour ago by this clock, but the server is three days further.
  const now = Date.now();
  const latest = [{ ...RUN, state: "succeeded", started_at: Math.floor(now / 1000) - 3600 }];
  const daily = {
    ...JOB,
    schedules: [{ kind: "incremental", weekdays: [0, 1, 2, 3, 4, 5, 6], minute: 0 }],
  };
  const date = { date: new Date(now + 3 * 86_400_000).toUTCString() };
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE], { headers: date });
    if (path === "/jobs") return Response.json([daily], { headers: date });
    return path === "/overview"
      ? Response.json({ ...EMPTY_OVERVIEW, latest }, { headers: date })
      : undefined;
  });
  await show(<Overview />);
  expect(document.querySelector<HTMLElement>(".health")?.dataset["state"]).toBe("look");
});

it("shows nothing of the period before when another one cannot be loaded", async () => {
  const today = Math.floor((Date.now() - new Date().getTimezoneOffset() * 60_000) / 86_400_000);
  const day = { day: today, device_id: 1, succeeded: 3, warnings: 0, failed: 1, bytes_uploaded: 9 };
  let broken = false;
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/jobs") return Response.json([JOB]);
    if (path.startsWith("/statistics/storage")) return Response.json(NO_STORAGE);
    if (path.startsWith("/statistics")) {
      return broken ? problem(500, "other") : Response.json([day]);
    }
    return path === "/overview" ? Response.json(EMPTY_OVERVIEW) : undefined;
  });
  await show(<StatisticsPage />);
  const hint = text("stat.success.hint", { good: "3", all: "4" });
  expect(shown()).toContain(hint);
  broken = true;
  await click(text("chart.days", { count: "7" }));
  expect(shown()).not.toContain(hint);
  expect(document.querySelectorAll(".column").length).toBe(0);
});

it("groups the history by day and opens a backup from there", async () => {
  const now = Math.floor(Date.now() / 1000);
  const today = { ...RUN, id: 8, started_at: now };
  const yesterday = { ...RUN, id: 7, started_at: now - 86_400, restorable: false };
  serve(({ path }) => (path.startsWith("/runs") ? Response.json([today, yesterday]) : undefined));
  await show(<History />);
  const days = [...document.querySelectorAll(".day h3")].map((day) => day.textContent);
  expect(days).toEqual([
    dayName(now * 1000, Date.now()),
    dayName((now - 86_400) * 1000, Date.now()),
  ]);
  expect(document.querySelector('a[href="/backups/8"]')?.textContent).toBe(text("browse.open"));
  expect(document.querySelector('a[href="/backups/7"]')).toBeNull();
});

it("leads from a restore back to its backup", async () => {
  const entry = {
    id: 11,
    snapshot_id: 7,
    job_name: "Documents",
    snapshot_at: 1_700_000_000,
    device_id: 1,
    device_name: "Laptop",
    ordered_at: 1_700_000_100,
    state: "running",
    kept: 0,
  };
  serve(({ path }) => Response.json(path === "/restores/11" ? entry : { id: 11, result: null }));
  await show(<RestorePage id={11} />);
  expect(shown()).toContain(text("restore.running"));
  expect(shown()).toContain(text("restore.on", { device: "Laptop" }));
  expect(document.querySelector('a[href="/backups/7"]')?.textContent).toBe(text("restore.back"));
});

it("keeps the headings of the history in order", async () => {
  const now = Math.floor(Date.now() / 1000);
  const restore = {
    id: 11,
    snapshot_id: 7,
    job_name: "Documents",
    snapshot_at: now,
    device_id: 1,
    device_name: "Laptop",
    ordered_at: now,
    state: "succeeded",
    kept: 0,
  };
  serve(({ path }) => {
    if (path === "/restores") return Response.json([restore]);
    return path.startsWith("/runs") ? Response.json([{ ...RUN, started_at: now }]) : undefined;
  });
  await show(<History />);
  const levels = [...document.querySelectorAll("h1, h2, h3")].map((heading) => heading.tagName);
  expect(levels).toEqual(["H1", "H2", "H2", "H3"]);
  expect(shown()).toContain(text("backups"));
});

it("shows how far a restore is, with a bar only once the total is known", async () => {
  const progress = {
    files: 3,
    bytes: 2048,
    kept: 1,
    failed: 0,
    total_files: 10,
    total_bytes: 9000,
  };
  let known: object | null = progress;
  const title = () => document.querySelector(".outcome h2")?.textContent;
  serve(({ path }) =>
    Response.json(
      path === "/restores/11"
        ? {
            id: 11,
            snapshot_id: 7,
            job_name: "Documents",
            snapshot_at: 1_700_000_000,
            device_id: 1,
            device_name: "Laptop",
            ordered_at: 1_700_000_100,
            state: "running",
            kept: 0,
            progress: known,
          }
        : { id: 11, result: null },
    ),
  );
  await show(<RestorePage id={11} />);
  expect(title()).toBe(text("state.running"));
  const bar = document.querySelector("progress");
  expect(bar?.getAttribute("value")).toBe("4");
  expect(bar?.getAttribute("max")).toBe("10");
  expect(shown()).toContain(
    text("restore.progress.of", { done: "4", total: "10", size: bytes(2048) }),
  );
  clear();
  known = { ...progress, total_files: null, total_bytes: null };
  await show(<RestorePage id={11} />);
  expect(document.querySelector("progress")).toBeNull();
  expect(shown()).toContain(text("restore.progress.count", { done: "4", size: bytes(2048) }));
  // Without a word from the computer it may as well be waiting.
  clear();
  known = null;
  await show(<RestorePage id={11} />);
  expect(title()).toBe(text("restore.open"));
});

it("says calmly that a restore was cancelled", async () => {
  serve(() => Response.json({ id: 11, result: { result: "cancelled" } }));
  await show(<RestorePage id={11} />);
  expect(shown()).toContain(text("restore.cancelled"));
  expect(shown()).not.toContain(text("restore.failed"));
  expect(document.querySelector(".outcome")?.getAttribute("data-state")).toBe("cancelled");
  expect(document.querySelector("progress")).toBeNull();
});

it("lists a cancelled restore as cancelled", async () => {
  const restore = {
    id: 11,
    snapshot_id: 7,
    job_name: "Documents",
    snapshot_at: 1_700_000_000,
    device_id: 1,
    device_name: "Laptop",
    ordered_at: 1_700_000_100,
    state: "cancelled",
    kept: 0,
  };
  serve(({ path }) => Response.json(path === "/restores" ? [restore] : []));
  await show(<History />);
  expect(shown()).toContain(text("state.cancelled"));
  expect(shown()).not.toContain(text("state.failed"));
});

it("offers to search on when a part of the search fails, without saying nothing is there", async () => {
  let failing = true;
  serve(({ path }) => {
    if (!path.startsWith("/snapshots/7/search")) {
      return BACKUP([{ ...entry("me", "directory", null), path: "C:/Users/me" }])({ path });
    }
    if (path.includes("after=")) {
      if (failing) return problem(500, "other");
      return Response.json({ entries: [entry("report.pdf", "file", 5)], next: null });
    }
    return Response.json({ entries: [], next: "C:/Users/me/a" });
  });
  await show(<SnapshotPage id={7} path={null} />);
  const search = document.querySelector<HTMLInputElement>("input[type=search]");
  if (!search) throw new Error("no search");
  type(search, "report");
  await afterTyping();
  await settle();
  expect(shown()).not.toContain(text("browse.search.none", { query: "report" }));
  failing = false;
  await click(text("retry"));
  expect(document.querySelectorAll(".entry").length).toBe(1);
  expect(shown()).not.toContain(text("retry"));
});

it("stops asking about a restore once it is answered", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    const asked: string[] = [];
    serve(({ path }) => {
      asked.push(path);
      return Response.json(
        path === "/commands/11" ? { id: 11, result: { result: "cancelled" } } : undefined,
      );
    });
    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);
    await act(async () => {
      root.render(<RestorePage id={11} />);
      await vi.advanceTimersByTimeAsync(50);
    });
    expect(shown()).toContain(text("restore.cancelled"));
    const before = asked.length;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30_000);
    });
    expect(asked.length).toBe(before);
    act(() => {
      root.unmount();
    });
  } finally {
    vi.useRealTimers();
  }
});
