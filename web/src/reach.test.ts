import { expect, it } from "vitest";

import type { JobStorage, PastRun, Retention, Schedule } from "./api";
import { FLOOR_DAYS, growthOf, reachOf, roomFor } from "./reach";

const DAY = 86_400;
const NOW = 1000 * DAY;

interface Kept {
  day: number;
  full: boolean;
}

/** The rules of `not_kept` in `server/src/store/retention.rs`, for backups of whole days, newest first. */
function keptOf(all: Kept[], { keepLast, keepDays }: Retention, today: number): number[] {
  if (keepLast === null && keepDays === null) return all.map(({ day }) => day);
  const newest = all[0]?.day ?? 0;
  const newestFull = all.find(({ full }) => full)?.day;
  return all
    .filter(
      ({ day }, index) =>
        index === 0 ||
        day === newestFull ||
        (keepLast !== null && (index < keepLast || day >= today - FLOOR_DAYS)) ||
        (keepDays !== null && day >= newest - keepDays),
    )
    .map(({ day }) => day);
}

/** One each day up to `last`, a full one every seven, as in the tests of the server. */
const daily = (last: number): Kept[] =>
  Array.from({ length: last }, (_, index) => last - index).map((day) => ({
    day,
    full: day % 7 === 1,
  }));

const rule = (keepLast: number | null, keepDays: number | null): Retention => ({
  keepLast,
  keepDays,
});
const EVERY_DAY = [0, 1, 2, 3, 4, 5, 6];
const plan = (weekdays: number[], minute = 720): Schedule => ({
  kind: "incremental",
  weekdays,
  minute,
});

it("goes by the same rules as the server", () => {
  // The cases of retention.rs, long after the last backup.
  const all = daily(20);
  expect(keptOf(all, rule(3, null), 1000)).toEqual([20, 19, 18, 15]);
  expect(keptOf(all, rule(null, 2), 1000)).toEqual([20, 19, 18, 15]);
  expect(keptOf(all, rule(2, 6), 1000)).toEqual([20, 19, 18, 17, 16, 15, 14]);
  expect(keptOf(all, rule(1, null), 1000)).toEqual([20, 15]);
  expect(keptOf(all, rule(null, null), 1000).length).toBe(20);
});

it("names the day the server keeps the oldest backup of, with one each day", () => {
  const today = 400;
  const all = daily(today);
  const rules = [rule(3, null), rule(30, null), rule(null, 2), rule(null, 90), rule(2, 6)];
  for (const each of [...rules, rule(60, 20), rule(20, 60), rule(1, null)]) {
    const reach = reachOf(each, [plan(EVERY_DAY)], false);
    const kept = keptOf(all, each, today);
    // The newest full one stays too, but alone it is no way back day by day.
    const days = kept.filter((day, index) => index === 0 || kept[index - 1] === day + 1);
    expect(reach).toEqual({ kind: "about", days: today - (days.at(-1) ?? 0) });
  }
});

it("counts by the schedule, and promises the shortest there can be", () => {
  const last = (keepLast: number, schedules: Schedule[]) =>
    reachOf(rule(keepLast, null), schedules, false);
  expect(last(11, [plan([0])])).toEqual({ kind: "about", days: 70 });
  // Twice a day, and the same moment in two schedules makes one backup.
  expect(last(61, [plan(EVERY_DAY, 0), plan(EVERY_DAY, 720), plan([3], 720)])).toEqual({
    kind: "about",
    days: 30,
  });
  // Monday and Tuesday: 21 weeks and, at worst, one day.
  expect(last(44, [plan([0, 1])])).toEqual({ kind: "about", days: 148 });
});

it("promises only what stays in any case when nobody knows how often it runs", () => {
  expect(reachOf(rule(100, null), [], false)).toEqual({ kind: "at_least", days: 14 });
  expect(reachOf(rule(100, 30), [plan(EVERY_DAY)], true)).toEqual({ kind: "at_least", days: 30 });
  // By days it does not matter how often.
  expect(reachOf(rule(null, 5), [], true)).toEqual({ kind: "about", days: 5 });
});

it("keeps everything without a rule, and says nothing about half a number", () => {
  expect(reachOf(rule(null, null), [plan(EVERY_DAY)], false)).toEqual({ kind: "all" });
  expect(reachOf(rule(0, null), [plan(EVERY_DAY)], false)).toBeNull();
  expect(reachOf(rule(3, Number.NaN), [plan(EVERY_DAY)], false)).toBeNull();
});

const run = (daysAgo: number, details: Partial<PastRun> = {}): PastRun => ({
  id: daysAgo,
  jobId: 3,
  kind: "incremental",
  state: "succeeded",
  startedAt: NOW - daysAgo * DAY,
  restorable: true,
  filesSkipped: 0,
  ...details,
});
const storage = (details: Partial<JobStorage>): JobStorage[] => [
  { jobId: 3, deviceId: 1, latestBytes: 1000, snapshots: 50, bytesUploaded: 300, ...details },
];

it("estimates the room from what the backups of the last weeks added", () => {
  const history = [run(1), run(5), run(20)];
  const growth = growthOf(3, storage({}), history, 30, NOW);
  expect(growth).toEqual({ latestBytes: 1000, dayBytes: 10 });
  expect(growth && roomFor(growth, 90)).toBe(1900);
  // A new job: the first backup sent everything and does not count as a change.
  const young = growthOf(3, storage({ snapshots: 3, bytesUploaded: 1400 }), history, 30, NOW);
  expect(young).toEqual({ latestBytes: 1000, dayBytes: 20 });
});

it("gives no figure without enough to go by", () => {
  const enough = [run(1), run(5), run(20)];
  expect(growthOf(3, [], enough, 30, NOW)).toBeNull();
  expect(growthOf(4, storage({}), enough, 30, NOW)).toBeNull();
  expect(growthOf(3, storage({ latestBytes: 0 }), enough, 30, NOW)).toBeNull();
  expect(growthOf(3, storage({}), enough.slice(1), 30, NOW)).toBeNull();
  expect(growthOf(3, storage({}), [run(1), run(2), run(3)], 30, NOW)).toBeNull();
  const failed = [run(1), run(5), run(20, { restorable: false })];
  expect(growthOf(3, storage({}), failed, 30, NOW)).toBeNull();
});
