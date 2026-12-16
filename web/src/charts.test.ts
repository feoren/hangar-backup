import { expect, it } from "vitest";

import { NEW_JOB, type Run } from "./api";
import { roundUp } from "./Charts";
import { needsLook } from "./Health";

const JOB = { ...NEW_JOB, id: 3, deviceId: 1 };
const TEN = { kind: "full", minute: 600 } as const;
const GOOD: Run = {
  id: 7,
  jobId: 3,
  jobName: "Documents",
  deviceId: 1,
  deviceName: "Laptop",
  kind: "full",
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
    2, 2, 2, 4, 10, 10, 20, 2000, 10_000_000,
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
  expect(needsLook(weekly, hoursAgo(50), noon)).toBe(false);
  expect(needsLook(weekly, hoursAgo(51), noon)).toBe(true);
});
