// Backups are found by when they were made: "today", "yesterday", "Monday, 14 December".

import { language } from "./text";

/** Midnight of the day the moment lies in, where the reader is. */
export function dayStart(ms: number): number {
  const moment = new Date(ms);
  return new Date(moment.getFullYear(), moment.getMonth(), moment.getDate()).getTime();
}

const upper = (said: string, locale: string) =>
  said.charAt(0).toLocaleUpperCase(locale) + said.slice(1);

/** "Today" and "Yesterday", before that the weekday and the date; the year only when it is
 * another one. */
export function dayName(ms: number, nowMs: number, locale: string = language): string {
  const start = dayStart(ms);
  // Rounded: a day with a change of summer time has 23 or 25 hours.
  const ago = Math.round((dayStart(nowMs) - start) / 86_400_000);
  if (ago === 0 || ago === 1) {
    const relative = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
    return upper(relative.format(-ago, "day"), locale);
  }
  const sameYear = new Date(start).getFullYear() === new Date(nowMs).getFullYear();
  return new Intl.DateTimeFormat(locale, {
    weekday: "long",
    day: "numeric",
    month: "long",
    ...(sameYear ? {} : { year: "numeric" }),
  }).format(start);
}

/** The time of day, "01:10". */
export const clock = (ms: number, locale: string = language) =>
  new Intl.DateTimeFormat(locale, { timeStyle: "short" }).format(ms);

/** For a list that names the day in each line: "Today, 01:10", before that "Mon 14 Dec, 01:10". */
export function shortMoment(ms: number, nowMs: number, locale: string = language): string {
  if (dayStart(nowMs) - dayStart(ms) < 2 * 86_400_000 - 3_600_000) return moment(ms, nowMs, locale);
  return shortDate(ms, nowMs, locale);
}

function shortDate(ms: number, nowMs: number, locale: string): string {
  const sameYear = new Date(ms).getFullYear() === new Date(nowMs).getFullYear();
  return new Intl.DateTimeFormat(locale, {
    weekday: "short",
    day: "numeric",
    month: "short",
    ...(sameYear ? {} : { year: "numeric" }),
    hour: "2-digit",
    minute: "2-digit",
  }).format(ms);
}

/** "Today, 01:10". */
export const moment = (ms: number, nowMs: number, locale: string = language) =>
  `${dayName(ms, nowMs, locale)}, ${clock(ms, locale)}`;

/** For the middle of a sentence about what is to come: "18:00", "tomorrow, 07:00", then "Mon 28 Dec,
 * 07:00". */
export function comingMoment(ms: number, nowMs: number, locale: string = language): string {
  const ahead = Math.round((dayStart(ms) - dayStart(nowMs)) / 86_400_000);
  if (ahead <= 0) return clock(ms, locale);
  if (ahead === 1) {
    const relative = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
    return `${relative.format(1, "day")}, ${clock(ms, locale)}`;
  }
  return shortDate(ms, nowMs, locale);
}

export interface DayGroup<T> {
  startMs: number;
  items: T[];
}

/** Items in their order, in one group for each day; items of one day must lie together, as in a
 * list sorted by time. */
export function byDay<T>(items: readonly T[], at: (item: T) => number): DayGroup<T>[] {
  const groups: DayGroup<T>[] = [];
  for (const item of items) {
    const startMs = dayStart(at(item));
    const last = groups.at(-1);
    if (last?.startMs === startMs) last.items.push(item);
    else groups.push({ startMs, items: [item] });
  }
  return groups;
}
