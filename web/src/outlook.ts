// What the measured storage says about the time ahead, and how a long period is cut into columns.

import type { StorageDay } from "./api";

/** The days of a period in groups of `size`, counted back from today, so the newest is whole. What
 * is left at the start joins the first group: alone it would look like a drop. */
export function grouped(days: number, size: number): { from: number; length: number }[] {
  const whole = Math.max(1, Math.floor(days / size));
  const first = days - (whole - 1) * size;
  return Array.from({ length: whole }, (_, index) =>
    index === 0 ? { from: 0, length: first } : { from: first + (index - 1) * size, length: size },
  );
}

export interface Outlook {
  /** Days until nothing is free. */
  days: number;
  /** How precisely that can be said. */
  when: "days" | "months" | "years";
}

/** Fewer measured days, or days closer together, say nothing about the ones to come. */
const ENOUGH_DAYS = 14;
/** What was long ago says little about how it grows now. */
const LOOKED_AT = 90;

/** When the storage is full if it goes on growing as it did; `null` when nobody can tell or when it
 * does not grow. */
export function outlook(measured: StorageDay[], free: number | null): Outlook | null {
  const last = measured.at(-1);
  if (free === null || last === undefined) return null;
  const days = measured.filter(({ day }) => day > last.day - LOOKED_AT);
  const span = last.day - (days[0]?.day ?? last.day);
  if (days.length < ENOUGH_DAYS || span < ENOUGH_DAYS) return null;
  // The straight line that fits best.
  const middle = days.reduce((sum, { day }) => sum + day, 0) / days.length;
  const mean = days.reduce((sum, { storedBytes }) => sum + storedBytes, 0) / days.length;
  const above = days.reduce(
    (sum, { day, storedBytes }) => sum + (day - middle) * (storedBytes - mean),
    0,
  );
  const spread = days.reduce((sum, { day }) => sum + (day - middle) ** 2, 0);
  const growth = above / spread;
  if (growth <= 0) return null;
  const left = free / growth;
  return { days: left, when: left > 3 * 365 ? "years" : left > 60 ? "months" : "days" };
}
