import { expect, it } from "vitest";

import { NEW_JOB, type Run } from "./api";
import { roundUp, smoothPath } from "./Charts";
import { change, share } from "./format";
import { needsLook } from "./Health";
import { trend } from "./StatisticsPage";
import { text } from "./text";

const JOB = { ...NEW_JOB, id: 3, deviceId: 1 };
const TEN = { kind: "full", minute: 600 } as const;
const GOOD: Run = {
  id: 7,
  jobId: 3,
  jobName: "Documents",
  deviceId: 1,
  deviceName: "Laptop",
  kind: "full",
  trigger: "schedule",
  state: "succeeded",
  startedAt: 0,
  finishedAt: 0,
  stats: {
    files: 0,
    folders: 0,
    bytes: 0,
    filesRead: 0,
    bytesRead: 0,
    bytesUploaded: 0,
    filesSkipped: 0,
  },
  currentPath: null,
  message: null,
  restorable: true,
};

it("ends an axis at a round number that nothing exceeds", () => {
  expect([0, 1, 2, 3, 5, 10, 11, 1500, 4_100_000].map(roundUp)).toEqual([
    2, 2, 2, 4, 6, 10, 20, 2000, 6_000_000,
  ]);
});

it("notices a job without a good backup or with a missing one", () => {
  // A Monday at noon. The job is due every day at 10.
  const noon = new Date(2026, 5, 15, 12).getTime();
  const hoursAgo = (hours: number) => ({
    ...GOOD,
    startedAt: noon / 1000 - hours * 3600,
  });
  const daily = { ...JOB, schedules: [{ ...TEN, weekdays: [0, 1, 2, 3, 4, 5, 6] }] };
  expect(needsLook(daily, undefined, noon)).toBe(true);
  expect(needsLook(daily, { ...hoursAgo(1), state: "failed" }, noon)).toBe(true);
  expect(needsLook(daily, { ...hoursAgo(1), restorable: false }, noon)).toBe(true);
  expect(needsLook(daily, hoursAgo(2), noon)).toBe(false);
  // One time missed is not yet a day.
  expect(needsLook(daily, hoursAgo(26), noon)).toBe(false);
  expect(needsLook(daily, hoursAgo(27), noon)).toBe(true);
  expect(needsLook({ ...daily, enabled: false }, hoursAgo(900), noon)).toBe(false);
  const weekly = { ...JOB, schedules: [{ ...TEN, weekdays: [5] }] };
  const moved = { ...daily, enabled: false };
  expect(needsLook({ ...moved, held: "restoring" }, undefined, noon)).toBe(false);
  expect(needsLook({ ...moved, held: "restore_failed" }, undefined, noon)).toBe(true);
  expect(needsLook(weekly, hoursAgo(50), noon)).toBe(false);
  expect(needsLook(weekly, hoursAgo(51), noon)).toBe(true);
});

it("draws a line that never swings below zero or above its highest day", () => {
  const points: [number, number][] = [0, 0, 0, 100, 0, 0, 40, 40].map((y, x) => [x * 10, 100 - y]);
  const numbers = smoothPath(points)
    .split(/[MC ,]/)
    .filter(Boolean)
    .map(Number);
  const heights = numbers.filter((_, index) => index % 2 === 1);
  expect(Math.min(...heights)).toBeGreaterThanOrEqual(0);
  expect(Math.max(...heights)).toBeLessThanOrEqual(100);
  expect(smoothPath([])).toBe("");
});

it("compares with the period before only when it had anything", () => {
  expect(trend(5, 0, 30)).toBeNull();
  expect(trend(100, 100.5, 30)).toEqual({
    sentence: text("chart.same", { count: "30" }),
    badge: null,
  });
  const less = trend(50, 100, 30);
  expect(less?.sentence).toBe(text("chart.less", { share: share(0.5), count: "30" }));
  expect(less?.badge).toBe(change(-0.5));
  const more = trend(150, 100, 30);
  expect(more?.sentence).toBe(text("chart.more", { share: share(0.5), count: "30" }));
  expect(more?.badge).toBe(change(0.5));
});
