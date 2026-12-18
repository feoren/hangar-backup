// The server's clock, and the calendar days of this one.
//
// The server counts the days of `GET /statistics` on a clock a fixed number of minutes ahead of
// UTC. A calendar day here begins at midnight, which is a day start of the server for the offset
// in force at that midnight; across a change to or from summer time the offsets differ. All runs
// from one midnight on are the sum of the server's days from there, asked with that offset, so a
// calendar day is what lies between its midnight and the next one, each taken with its own offset.

import type { DayFigures } from "./api";

const DAY_MS = 86_400_000;
const MINUTE_MS = 60_000;

// How far the server's clock is ahead of this one.
let aheadMs = 0;
let known = false;

/** Learns the server's clock from the `date` of an answer asked at `sentMs` and read at
 * `receivedMs`. */
export function noteServerDate(header: string | null, sentMs: number, receivedMs: number) {
  if (header === null) return;
  const serverMs = Date.parse(header);
  if (Number.isNaN(serverMs)) return;
  // The date names whole seconds, and the server wrote it somewhere between asking and reading.
  const estimate = serverMs + 500 - (sentMs + receivedMs) / 2;
  const doubt = 1000 + (receivedMs - sentMs) / 2;
  // An answer within that doubt says nothing new; times shown stay calm.
  if (!known || Math.abs(estimate - aheadMs) > doubt) {
    aheadMs = estimate;
    known = true;
  }
}

/** Now by the server's clock, as far as its answers tell; this clock's until one has. */
export const serverNow = () => Date.now() + aheadMs;

/** Forgets what answers told about the server's clock. */
export function forgetServerClock() {
  aheadMs = 0;
  known = false;
}

/** A midnight here and the minutes ahead of UTC that make it a day start of the server. */
export interface Stop {
  ms: number;
  offset: number;
}

const serverDay = ({ ms, offset }: Stop) => Math.floor((ms + offset * MINUTE_MS) / DAY_MS);

/** The offset in force at `ms` by this clock. Where a midnight is skipped, the day begins with the
 * first moment after the gap, a day start for the offset before it. */
function offsetAt(ms: number): number {
  const candidates = [ms, ms - 1].map((moment) => -new Date(moment).getTimezoneOffset());
  const fitting = candidates.find((offset) => (ms + offset * MINUTE_MS) % DAY_MS === 0);
  return fitting ?? candidates[0] ?? 0;
}

/** The midnights of the `days` calendar days up to the one of `nowMs`, oldest first, and the one
 * after them. */
export function midnights(nowMs: number, days: number): Stop[] {
  const now = new Date(nowMs);
  return Array.from({ length: days + 1 }, (_, index) => {
    const ms = new Date(
      now.getFullYear(),
      now.getMonth(),
      now.getDate() - days + 1 + index,
    ).getTime();
    return { ms, offset: offsetAt(ms) };
  });
}

/** The label of the calendar day that begins at `ms`, for `shortDay`. */
export function dayMs(ms: number): number {
  const day = new Date(ms);
  return Date.UTC(day.getFullYear(), day.getMonth(), day.getDate());
}

/** The questions for the server: one per offset, back to its first midnight. One day more, in case
 * the server's clock has not yet reached the day that this one has. */
export function askings(stops: Stop[], nowMs: number): { offset: number; days: number }[] {
  const first = new Map<number, number>();
  for (const stop of stops) {
    first.set(stop.offset, Math.min(first.get(stop.offset) ?? Infinity, serverDay(stop)));
  }
  return [...first].flatMap(([offset, day]) => {
    const today = serverDay({ ms: nowMs, offset });
    // Nothing has happened yet after a midnight still to come.
    return day > today ? [] : [{ offset, days: today - day + 2 }];
  });
}

type Counted = Omit<DayFigures, "day" | "deviceId">;
const FIELDS = ["succeeded", "warnings", "failed", "bytesUploaded"] as const;

/** The figures per calendar day between the stops, `day` counting from 0 at the first one. Days
 * without runs are missing, as in the server's answer. */
export function localFigures(stops: Stop[], answers: Map<number, DayFigures[]>): DayFigures[] {
  const devices = [...new Set([...answers.values()].flat().map(({ deviceId }) => deviceId))];
  const since = (stop: Stop, deviceId: number): Counted => {
    const from = serverDay(stop);
    const counted: Counted = { succeeded: 0, warnings: 0, failed: 0, bytesUploaded: 0 };
    for (const figure of answers.get(stop.offset) ?? []) {
      if (figure.deviceId !== deviceId || figure.day < from) continue;
      for (const name of FIELDS) counted[name] += figure[name];
    }
    return counted;
  };
  return stops.slice(0, -1).flatMap((stop, day) => {
    const next = stops[day + 1];
    if (!next) return [];
    return devices.flatMap((deviceId) => {
      const [from, to] = [since(stop, deviceId), since(next, deviceId)];
      // Never less than nothing, should a run end between two answers.
      const between = (name: (typeof FIELDS)[number]) => Math.max(0, from[name] - to[name]);
      const figure: DayFigures = {
        day,
        deviceId,
        succeeded: between("succeeded"),
        warnings: between("warnings"),
        failed: between("failed"),
        bytesUploaded: between("bytesUploaded"),
      };
      return FIELDS.some((name) => figure[name] > 0) ? [figure] : [];
    });
  });
}
