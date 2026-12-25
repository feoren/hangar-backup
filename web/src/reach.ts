// How far back a job can go, from its schedule and what it keeps, by the rules of
// `server/src/store/retention.rs`, and about how much room that takes. The server decides what goes;
// this only says beforehand what it comes to.

import type { JobStorage, PastRun, Retention, Schedule } from "./api";

const DAY_SECONDS = 86_400;
const WEEK_DAYS = 7;
const DAY_MINUTES = 24 * 60;

/** With a number of backups all from so many days stay in any case (`KEEP_LAST_FLOOR_MS`). */
export const FLOOR_DAYS = 14;

export type Reach =
  /** No rule, so nothing goes. */
  | { kind: "all" }
  | { kind: "about"; days: number }
  /** How often it runs is not known, so only what stays in any case. */
  | { kind: "at_least"; days: number };

/** The minutes of a week at which a backup begins. Two for the same moment make one backup. */
function momentsOf(schedules: Schedule[]): number[] {
  const all = schedules.flatMap(({ weekdays, minute }) =>
    weekdays.map((day) => day * DAY_MINUTES + minute),
  );
  return [...new Set(all)].sort((one, other) => one - other);
}

/**
 * The days between the newest of so many backups and the oldest, whichever of the week the newest is:
 * the shortest there can be, so nobody is promised more.
 */
function daysOf(backups: number, moments: number[]): number {
  const steps = backups - 1;
  const weeks = Math.floor(steps / moments.length);
  const left = steps % moments.length;
  const week = WEEK_DAYS * DAY_MINUTES;
  const spans = moments.map((newest, index) => {
    const oldest = moments[(index - left + moments.length) % moments.length] ?? newest;
    return left === 0 ? 0 : (newest - oldest + week) % week;
  });
  return weeks * WEEK_DAYS + Math.min(...spans) / DAY_MINUTES;
}

const isRule = (value: number | null) => value !== null && Number.isInteger(value) && value > 0;

/**
 * `connects` says that a drive starts backups as well, which nobody can count beforehand. `null` while
 * something is not typed completely.
 */
export function reachOf(
  { keepLast, keepDays }: Retention,
  schedules: Schedule[],
  connects: boolean,
): Reach | null {
  if ([keepLast, keepDays].some((value) => value !== null && !isRule(value))) return null;
  if (keepLast === null) return keepDays === null ? { kind: "all" } : about(keepDays);
  // A backup stays as long as one of the rules keeps it.
  const sure = Math.max(FLOOR_DAYS, keepDays ?? 0);
  const moments = momentsOf(schedules);
  if (connects || moments.length === 0) return { kind: "at_least", days: sure };
  return about(Math.max(sure, Math.floor(daysOf(keepLast, moments))));
}

const about = (days: number): Reach => ({ kind: "about", days });

/** Less than so many days say little about the others. */
const ENOUGH_DAYS = 7;
const ENOUGH_BACKUPS = 3;

export interface Growth {
  /** The size of the files in the newest backup. */
  latestBytes: number;
  /** What a day adds. */
  dayBytes: number;
}

/**
 * What a job adds each day, from the runs of the last `days` and what they sent; `null` when that is
 * too little to go by.
 */
export function growthOf(
  job: number,
  storage: JobStorage[],
  history: PastRun[],
  days: number,
  nowSeconds: number,
): Growth | null {
  const known = storage.find(({ jobId }) => jobId === job);
  const since = nowSeconds - days * DAY_SECONDS;
  const runs = history.filter(
    (run) => run.jobId === job && run.restorable && run.startedAt >= since,
  );
  if (!known || known.latestBytes <= 0 || runs.length < ENOUGH_BACKUPS) return null;
  const first = Math.min(...runs.map(({ startedAt }) => startedAt));
  const seen = (nowSeconds - first) / DAY_SECONDS;
  if (seen < ENOUGH_DAYS) return null;
  // All its backups are from this time: then the first one, which sends everything, is among them.
  const isNew = known.snapshots <= runs.length;
  const added = isNew ? known.bytesUploaded - known.latestBytes : known.bytesUploaded;
  return {
    latestBytes: known.latestBytes,
    dayBytes: Math.max(0, added) / (isNew ? seen : days),
  };
}

/** The newest state and what changes in as many days, before the server compresses it. */
export const roomFor = ({ latestBytes, dayBytes }: Growth, days: number) =>
  latestBytes + dayBytes * days;
