import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AddDevice, browserSystem, installLine, SETUP_FILE } from "./AddDevice";
import { EditJob, NewJob } from "./JobForm";
import { Overview } from "./Overview";
import { bytes, share } from "./format";
import { RestorePage } from "./RestorePage";
import { History, RunPage } from "./Runs";
import { SnapshotPage } from "./SnapshotPage";
import {
  clear,
  click,
  DEVICE,
  EMPTY_OVERVIEW,
  problem,
  RUN,
  sent,
  serve,
  show,
  shown,
  type,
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
  expect(sent).toEqual([{ path: "/jobs/3/run", header: "1", body: { kind: "incremental" } }]);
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
  const history = [{ ...past, restorable: false }];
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
      { path: "/installers/windows-x86_64", header: "1", body: { invite: enrollment } },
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
  const name = document.querySelector("input");
  if (name) type(name, " Documents ");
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
  await click(text("save"));
  expect(sent.at(-1)).toMatchObject({
    path: "/devices/1/jobs",
    body: {
      name: "Documents",
      enabled: true,
      method: "incremental",
      paths: ["C:/Users", "//nas/share"],
      excludes: [],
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
  await click(text("schedule.active"));
  await click(text("save"));
  expect(sent.at(-1)).toMatchObject({
    path: "/jobs/3",
    body: {
      enabled: false,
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

it("says what overwriting means before it restores", async () => {
  serve(({ path }) => {
    if (path === "/runs/7") return Response.json(RUN);
    if (path === "/devices") {
      return Response.json([DEVICE, { ...DEVICE, id: 2, name: "Server", platform: "linux" }]);
    }
    if (path.startsWith("/snapshots/7/entries")) {
      const entry = { path: "C:/Users/me", name: "me", type: "directory", size: null };
      return Response.json({ entries: [{ ...entry, modified_ns: 0 }], next: null });
    }
    return path === "/snapshots/7/restore" ? Response.json({ id: 11, result: null }) : undefined;
  });
  await show(<SnapshotPage id={7} path={null} />);
  await click(text("restore.all"));
  const submit = () => document.querySelector<HTMLButtonElement>("dialog [type=submit]");
  // Nowhere to put them yet.
  expect(submit()?.disabled).toBe(true);
  await click(text("restore.original"));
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

it("shows failed files before restored ones", async () => {
  const warnings = [{ path: "C:\\x\\lost.txt", message: "disk full" }];
  let result: object = { result: "restored", files: 5, bytes: 9, kept: 1, failed: 1, warnings };
  serve(() => Response.json({ id: 11, result }));
  await show(<RestorePage id={11} />);
  expect(shown()).toContain(text("restore.some_failed", { count: "1" }));
  expect(shown()).not.toContain(text("restore.done"));
  expect(shown().indexOf("lost.txt")).toBeGreaterThan(0);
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
  serve(({ path }) => Response.json(path === "/devices" ? [DEVICE] : RUN));
  await show(<RunPage id={7} />);
  expect(shown()).toContain("C:\\Users\\me\\open.pst");
  expect(shown()).toContain(text("warnings.more", { count: "2" }));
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
    if (path.startsWith("/statistics")) {
      asked.push(path);
      return Response.json([{ ...day, bytes_uploaded: 1500 }]);
    }
    return path === "/overview"
      ? Response.json({ ...EMPTY_OVERVIEW, source_bytes: 1000, stored_bytes: 250, free_bytes: 750 })
      : undefined;
  });
  await show(<Overview />);
  // Three of four, and a quarter of the size.
  expect(shown()).toContain(text("stat.success.hint", { good: "3", all: "4" }));
  expect(shown().match(/75\s?%/g)?.length).toBe(2);
  expect(document.querySelectorAll(".column").length).toBe(60);
  expect(document.querySelectorAll(".data tbody tr").length).toBe(2);
  // Twice the period and a day: the first half is what the charts compare with. Across a change to
  // or from summer time there is one question for each offset; the one of the oldest day is longest.
  const longest = () => Math.max(...asked.map((path) => Number(/days=(\d+)/.exec(path)?.[1])));
  expect(longest()).toBe(61);
  asked.length = 0;
  await click(text("chart.days", { count: "7" }));
  expect(document.querySelectorAll(".column").length).toBe(14);
  expect(longest()).toBe(15);
});

it("compares the period with the one before it", async () => {
  const today = Math.floor((Date.now() - new Date().getTimezoneOffset() * 60_000) / 86_400_000);
  const day = { device_id: 1, succeeded: 1, warnings: 0, failed: 0 };
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/jobs") return Response.json([JOB]);
    if (path.startsWith("/statistics")) {
      return Response.json([
        { ...day, day: today, bytes_uploaded: 1500 },
        { ...day, day: today - 30, bytes_uploaded: 1000 },
      ]);
    }
    return path === "/overview" ? Response.json(EMPTY_OVERVIEW) : undefined;
  });
  await show(<Overview />);
  // Half as much again of new data, as many backups, and the day before stays out of the figures.
  expect(shown()).toContain(text("chart.more", { share: share(0.5), count: "30" }));
  expect(shown()).toContain(text("chart.same", { count: "30" }));
  expect(shown()).toContain(text("chart.before", { count: "30" }));
  expect(shown()).toContain(text("stat.success.hint", { good: "1", all: "1" }));
  // The table of the line names the day before as well, beside the day itself.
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
  expect(links.map((link) => link.getAttribute("href"))).toEqual(["/jobs/3"]);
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
    if (path.startsWith("/statistics")) {
      return broken ? problem(500, "other") : Response.json([day]);
    }
    return path === "/overview" ? Response.json(EMPTY_OVERVIEW) : undefined;
  });
  await show(<Overview />);
  const hint = text("stat.success.hint", { good: "3", all: "4" });
  expect(shown()).toContain(hint);
  broken = true;
  await click(text("chart.days", { count: "7" }));
  expect(shown()).not.toContain(hint);
  expect(document.querySelectorAll(".column").length).toBe(0);
});
