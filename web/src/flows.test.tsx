// The ways somebody without any knowledge of backups goes: a first visit, a first job, a look at
// what needs them.

import { act } from "react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { DevicePage, DeviceSettingsPage } from "./DevicePage";
import { EditJob, NewJob } from "./JobForm";
import { Overview } from "./Overview";
import { daily, planOf } from "./Schedule";
import { clear, click, DEVICE, EMPTY_OVERVIEW, RUN, sent, serve, show, shown } from "./testing";
import { text } from "./text";

const JOB = {
  id: 3,
  device_id: 1,
  name: "Documents",
  paths: ["C:/Users/me"],
  excludes: [],
  enabled: true,
  method: "incremental",
  schedules: [],
  retention: { keep_last: 10, keep_days: 90 },
};

beforeEach(() => {
  history.replaceState(null, "", "/");
});
afterEach(clear);

/** The settings of the job that the form sent last. */
function savedSchedules(): unknown {
  const body = sent.at(-1)?.body;
  return typeof body === "object" && body !== null ? Reflect.get(body, "schedules") : undefined;
}

describe("plans when a job runs", () => {
  it("knows a plan by its times, and takes anything else as one of its own", () => {
    expect(planOf([], "incremental")).toBe("manual");
    expect(planOf(daily("incremental", 600), "incremental")).toBe("daily");
    expect(planOf(daily("differential", 600), "incremental")).toBe("custom");
    expect(planOf([{ kind: "full", weekdays: [4], minute: 0 }], "incremental")).toBe("weekly");
    expect(planOf([{ kind: "full", weekdays: [3, 4], minute: 0 }], "incremental")).toBe("custom");
    const shifted = daily("incremental", 600).map((one, index) =>
      index === 0 ? one : { ...one, minute: 601 },
    );
    expect(planOf(shifted, "incremental")).toBe("custom");
  });

  it("makes a weekly job and one only started by hand", async () => {
    serve(({ path }) => {
      if (path === "/devices") return Response.json([DEVICE]);
      return path === "/jobs"
        ? Response.json([{ ...JOB, schedules: daily("incremental", 600) }])
        : undefined;
    });
    await show(<EditJob id={3} />);
    const checked = () =>
      document.querySelector<HTMLInputElement>('[name="plan"]:checked')?.closest("label")
        ?.textContent;
    expect(checked()).toContain(text("plan.daily"));
    expect(document.querySelector<HTMLInputElement>("#plan-time")?.value).toBe("10:00");
    await click(text("plan.weekly"));
    const day = document.querySelector<HTMLSelectElement>("#plan-day");
    act(() => {
      if (!day) return;
      day.value = "4";
      day.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await click(text("save"));
    expect(savedSchedules()).toEqual([{ kind: "full", weekdays: [4], minute: 600 }]);
    await click(text("plan.manual"));
    await click(text("save"));
    expect(savedSchedules()).toEqual([]);
  });

  it("says what is missing before a new job can be made", async () => {
    serve(({ path }) => (path === "/devices" ? Response.json([DEVICE]) : undefined));
    await show(<NewJob deviceId={1} />);
    expect(shown()).toContain(text("job.missing.paths"));
    const create = [...document.querySelectorAll("button")].find(
      (button) => button.textContent === text("job.create"),
    );
    expect(create?.disabled).toBe(true);
  });
});

describe("the overview", () => {
  it("welcomes with the steps and one button when there is no computer", async () => {
    serve(({ path }) => {
      if (path === "/devices" || path === "/jobs") return Response.json([]);
      return path === "/overview" ? Response.json(EMPTY_OVERVIEW) : undefined;
    });
    await show(<Overview />);
    expect(shown()).toContain(text("welcome.title"));
    expect(document.querySelectorAll(".welcome-steps li").length).toBe(3);
    // No statistics of nothing.
    expect(document.querySelector(".statistics")).toBeNull();
    const steps = [...document.querySelectorAll("button, a.button")];
    expect(steps.map((one) => one.getAttribute("href"))).toEqual(["/start"]);
  });

  it("leads from a computer without a job to its first one", async () => {
    serve(({ path }) => {
      if (path === "/devices") return Response.json([DEVICE]);
      if (path === "/jobs") return Response.json([]);
      return path === "/overview" ? Response.json(EMPTY_OVERVIEW) : undefined;
    });
    await show(<Overview />);
    const first = document.querySelector(".job-none a");
    expect(first?.textContent).toBe(text("job.first"));
    expect(first?.getAttribute("href")).toBe("/devices/1/new-job");
    expect(shown()).toContain(text("health.none.next"));
  });

  it("says for each job what is wrong with it", async () => {
    const jobs = [JOB, { ...JOB, id: 4, name: "Photos" }, { ...JOB, id: 5, name: "Music" }];
    const latest = [
      { ...RUN, state: "failed", restorable: false },
      { ...RUN, id: 8, job_id: 5, state: "warnings" },
    ];
    serve(({ path }) => {
      if (path === "/devices") return Response.json([DEVICE]);
      if (path === "/jobs") return Response.json(jobs);
      return path === "/overview" ? Response.json({ ...EMPTY_OVERVIEW, latest }) : undefined;
    });
    await show(<Overview />);
    const lines = [...document.querySelectorAll(".health .look li")].map((li) => li.textContent);
    expect(lines).toEqual([
      `${JOB.name}${text("health.why.failed")}`,
      `Photos${text("health.why.never")}`,
      `Music${text("health.why.gaps")}`,
    ]);
  });
});

describe("backing up now", () => {
  const overview = (latest: object[]) => {
    serve(({ path }) => {
      if (path === "/devices") return Response.json([DEVICE]);
      if (path === "/jobs") return Response.json([JOB]);
      if (path === "/overview") return Response.json({ ...EMPTY_OVERVIEW, latest });
      return path === "/jobs/3/run" ? Response.json({ id: 9, result: null }) : undefined;
    });
  };

  it("makes the first backup a full one, with nothing to choose", async () => {
    overview([]);
    await show(<Overview />);
    expect(document.querySelector(".more-menu")).toBeNull();
    await click(text("run.start"));
    expect(sent).toEqual([
      { method: "POST", path: "/jobs/3/run", header: "1", body: { kind: "full" } },
    ]);
  });

  it("offers a full backup beside the job's own kind once there is one", async () => {
    overview([{ ...RUN, state: "succeeded" }]);
    await show(<Overview />);
    const menu = document.querySelector<HTMLDetailsElement>(".more-menu");
    act(() => menu?.querySelector("summary")?.click());
    expect(menu?.open).toBe(true);
    await click(text("run.full"));
    expect(sent).toEqual([
      { method: "POST", path: "/jobs/3/run", header: "1", body: { kind: "full" } },
    ]);
    // Choosing folds the menu.
    expect(menu?.open).toBe(false);
  });
});

it("keeps renaming and removing a computer apart from its jobs", async () => {
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/jobs") return Response.json([JOB]);
    return path === "/overview" ? Response.json(EMPTY_OVERVIEW) : undefined;
  });
  await show(<DevicePage id={1} />);
  expect(document.querySelector(".page-title")?.textContent).toContain(text("job.new"));
  expect(shown()).not.toContain(text("device.remove.short"));
  clear();
  await show(<DeviceSettingsPage id={1} />);
  expect(document.querySelector(".page-title")?.textContent).not.toContain(text("job.new"));
  expect(document.querySelector(".about")?.textContent).toContain(text("rename"));
  await click(text("device.remove.short"));
  expect(shown()).toContain(text("device.remove.lost"));
});

it("leads from each job straight to the files of its newest backup that restores", async () => {
  const past = (id: number, startedAt: number, restorable: boolean) => ({
    id,
    job_id: 3,
    kind: "full",
    state: "succeeded",
    started_at: startedAt,
    restorable,
    files_skipped: 0,
  });
  let latest: object[] = [{ ...RUN, state: "succeeded" }];
  let history: object[] = [];
  serve(({ path }) => {
    if (path === "/devices") return Response.json([DEVICE]);
    if (path === "/jobs") return Response.json([JOB]);
    return path === "/overview" ? Response.json({ ...EMPTY_OVERVIEW, latest, history }) : undefined;
  });
  const files = () => document.querySelector(".job-actions .files");
  await show(<Overview />);
  expect(files()?.textContent).toBe(text("job.files"));
  expect(files()?.getAttribute("href")).toBe("/backups/7");
  clear();
  // The last one failed: the one before it still has the files.
  latest = [{ ...RUN, state: "failed", restorable: false }];
  history = [past(5, 1_600_000_000, true), past(6, 1_650_000_000, true), past(4, 1, false)];
  await show(<Overview />);
  expect(files()?.getAttribute("href")).toBe("/backups/6");
  clear();
  history = [];
  await show(<Overview />);
  expect(files()).toBeNull();
});
