// The first steps: from a new server to the first backup, going on where the server says.

import { act } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import {
  fetchDevices,
  fetchJobs,
  fetchRuns,
  type Device,
  type Job,
  type Overview as OverviewValue,
  type Run,
} from "./api";
import { App } from "./App";
import { Overview } from "./Overview";
import { StartPage } from "./StartPage";
import { isFirstTime, placeOf } from "./start";
import { clear, click, sent, serveInvented, settle, show, shown } from "./testing";
import { text } from "./text";

beforeEach(() => {
  history.replaceState(null, "", "/start");
});
afterEach(() => {
  vi.useRealTimers();
  clear();
});

let some: { device: Device; job: Job; run: Run };
beforeAll(async () => {
  serveInvented();
  const [devices, jobs, runs] = await Promise.all([
    fetchDevices(),
    fetchJobs(),
    fetchRuns({ job: 1, before: null }),
  ]);
  if (!devices.ok || !jobs.ok || !runs.ok) throw new Error("nothing invented");
  const [device, job, run] = [devices.value[0], jobs.value[0], runs.value[0]];
  if (!device || !job || !run) throw new Error("nothing invented");
  some = { device, job, run };
  clear();
});

const device = (id: number, more: Partial<Device> = {}): Device => ({
  ...some.device,
  id,
  online: true,
  detached: false,
  ...more,
});
const job = (id: number, deviceId: number): Job => ({ ...some.job, id, deviceId });
const run = (jobId: number, restorable = false): Run => ({ ...some.run, jobId, restorable });
type Few = Pick<OverviewValue, "snapshots" | "latest" | "running">;
const NOTHING: Few = { snapshots: 0, latest: [], running: [] };
const known = (devices: Device[], jobs: Job[], overview: Partial<Few> = {}) => ({
  devices,
  jobs,
  overview: { ...NOTHING, ...overview },
});

describe("where somebody is", () => {
  it("follows from what the server has", () => {
    expect(placeOf(known([], []), false).step).toBe("key");
    expect(placeOf(known([], []), true).step).toBe("computer");
    expect(placeOf(known([device(1)], []), true)).toMatchObject({ step: "job", device: { id: 1 } });
    expect(placeOf(known([device(1)], [job(3, 1)]), true)).toMatchObject({
      step: "backup",
      job: { id: 3 },
    });
    expect(placeOf(known([device(1)], [job(3, 1)], { snapshots: 1 }), false).step).toBe("done");
    // An image is no snapshot of files, but a backup all the same.
    const image = known([device(1)], [job(3, 1)], { latest: [run(3, true)] });
    expect(placeOf(image, true).step).toBe("done");
  });

  it("is past the key once there is a computer, which holds after a reload", () => {
    expect(placeOf(known([device(1)], []), false).step).toBe("job");
    expect(placeOf(known([device(1)], [job(3, 1)]), false).step).toBe("backup");
    expect(placeOf(known([device(1, { detached: true })], []), false).step).toBe("key");
  });

  it("takes what runs, what is there now and nothing of a computer that went", () => {
    const jobs = [job(3, 1), job(4, 1)];
    const running = known([device(1)], jobs, { running: [run(3)] });
    expect(placeOf(running, true)).toMatchObject({ job: { id: 3 } });
    expect(placeOf(known([device(1)], jobs), true)).toMatchObject({ job: { id: 4 } });
    const two = [device(1), device(2, { online: false })];
    expect(placeOf(known(two, []), true)).toMatchObject({ device: { id: 1 } });
    expect(placeOf(known([device(1, { detached: true })], jobs), true).step).toBe("computer");
  });

  it("is over with the first backup, also while it runs", () => {
    expect(isFirstTime(known([], []))).toBe(true);
    expect(isFirstTime(known([], [], { snapshots: 1 }))).toBe(false);
    expect(isFirstTime(known([], [], { running: [run(1)] }))).toBe(false);
  });
});

const current = () => document.querySelector('.start-steps [aria-current="step"]')?.textContent;
const refresh = () => Promise.resolve();
const wait = (ms: number) =>
  act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });

describe("the first steps", () => {
  it("go from the key to the first backup, and on after a reload", async () => {
    let seconds = Math.floor(Date.now() / 1000);
    serveInvented({ fresh: true, clock: () => seconds });
    await show(<StartPage keySaved={false} refresh={refresh} />);
    expect(current()).toContain(text("start.key"));
    await click(text("start.key.later"));
    expect(current()).toContain(text("start.computer"));
    // What was put off is not done.
    expect(document.querySelectorAll('.start-steps [data-done="true"]').length).toBe(1);
    await click(text("device.add"));
    await settle();
    await wait(2_100);
    await click(text("move.go_on"));
    expect(current()).toContain(text("start.job"));
    expect(shown()).toContain(text("start.job.more"));
    expect(document.querySelector("#excludes")).toBeNull();
    await settle();
    await click(text("start.job.save"));
    await settle();
    const paths = sent.map(({ path }) => path.replace(/\d+/g, "#"));
    expect(paths.slice(-2)).toEqual(["/devices/#/jobs", "/jobs/#/run"]);
    expect(sent.at(-1)?.body).toEqual({ kind: "full" });
    expect(current()).toContain(text("start.backup"));
    expect(document.querySelector("progress")).not.toBeNull();
    // As after a reload: nothing here remembers the step.
    act(() => {
      document.body.innerHTML = "";
    });
    clear();
    seconds += 1;
    await show(<StartPage keySaved={false} refresh={refresh} />);
    expect(current()).toContain(text("start.backup"));
    expect(shown()).toContain(text("key.unsaved"));
    clear();
    await show(<StartPage keySaved refresh={refresh} />);
    expect(current()).toContain(text("start.backup"));
    expect(shown()).not.toContain(text("key.unsaved"));
    clear();
    seconds += 60;
    await show(<StartPage keySaved refresh={refresh} />);
    expect(shown()).toContain(text("start.done"));
    expect(current()).toBeUndefined();
    expect(document.querySelector('a[href^="/backups/"]')).not.toBeNull();
  });

  it("begin after the password of a new server and are offered in the overview", async () => {
    serveInvented({ fresh: true });
    await show(<App />);
    await settle();
    expect(current()).toContain(text("start.key"));
    expect(document.querySelectorAll(".notice.banner").length).toBe(0);
    clear();
    history.replaceState(null, "", "/");
    await show(<Overview />);
    expect(document.querySelector('a[href="/start"]')?.textContent).toBe(text("start.begin"));
    clear();
    await fetch("/api/v1/enrollments", { method: "POST", body: "{}" });
    await show(<Overview />);
    expect(document.querySelector('a[href="/start"]')?.textContent).toBe(text("start.go_on"));
  });

  it("are not offered once there is a backup", async () => {
    serveInvented();
    await show(<Overview />);
    expect(document.querySelector('a[href="/start"]')).toBeNull();
    clear();
    serveInvented();
    await show(<StartPage keySaved refresh={refresh} />);
    expect(shown()).toContain(text("start.done"));
  });
});
