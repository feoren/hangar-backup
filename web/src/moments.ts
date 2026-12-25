// The backups of a job by the time they were made, page after page back in time.

import { fetchRuns, RUNS_PER_PAGE, type Answer, type Run } from "./api";
import { byDay } from "./days";
import { shownState } from "./RunParts";

export interface Moments {
  /** Those that can be opened, newest first. */
  runs: Run[];
  /** What is older than this run is not known yet; `null` once everything is. */
  before: number | null;
  /** When the oldest known run began, in seconds, also of one that cannot be opened. */
  since: number;
}

const NONE: Moments = { runs: [], before: null, since: Infinity };

/** One page more, further back. */
export async function olderMoments(job: number, known: Moments): Promise<Answer<Moments>> {
  const answer = await fetchRuns({ job, before: known.before });
  if (!answer.ok) return answer;
  const page = answer.value;
  return {
    ok: true,
    value: {
      runs: [...known.runs, ...page.filter(({ restorable }) => restorable)].sort(
        (one, other) => other.startedAt - one.startedAt,
      ),
      before: page.length < RUNS_PER_PAGE ? null : (page.at(-1)?.id ?? null),
      since: page.reduce((first, { startedAt }) => Math.min(first, startedAt), known.since),
    },
  };
}

/** Looks at no more than this many pages for the backup that is open. */
const MOST_PAGES = 20;

/** Back to the open backup at least, so the ones right before and after it are among them. What
 * cannot be loaded is left out: this one can still be browsed. */
export async function momentsAround(run: Run): Promise<Moments> {
  let known = NONE;
  for (let page = 0; page < MOST_PAGES; page += 1) {
    const answer = await olderMoments(run.jobId, known);
    if (!answer.ok) break;
    known = answer.value;
    const at = known.runs.findIndex(({ id }) => id === run.id);
    // With the one before it, or the arrow would end here.
    if ((at >= 0 && at < known.runs.length - 1) || known.before === null) break;
  }
  if (known.runs.some(({ id }) => id === run.id)) return known;
  const runs = [...known.runs, run].sort((one, other) => other.startedAt - one.startedAt);
  return { ...known, runs, since: Math.min(known.since, run.startedAt) };
}

export type DayState = "complete" | "gaps";

/** The best a day has to offer. */
export const dayState = (runs: Run[]): DayState =>
  runs.some((run) => ["succeeded", "noted"].includes(shownState(run))) ? "complete" : "gaps";

export const runsByDay = (runs: Run[]) =>
  new Map(byDay(runs, ({ startedAt }) => startedAt * 1000).map((day) => [day.startMs, day.items]));

/** A day here, `days` later: by the calendar, for not every day has 24 hours. */
export function plusDays(ms: number, days: number): number {
  const day = new Date(ms);
  return new Date(day.getFullYear(), day.getMonth(), day.getDate() + days).getTime();
}

/** The same day of another month, or its last one. */
export function plusMonths(ms: number, months: number): number {
  const day = new Date(ms);
  const last = new Date(day.getFullYear(), day.getMonth() + months + 1, 0);
  last.setDate(Math.min(day.getDate(), last.getDate()));
  return last.getTime();
}

/** 0 for Monday, as in the schedule of a job. */
export const weekdayOf = (ms: number) => (new Date(ms).getDay() + 6) % 7;

/** The weeks of the month that `ms` lies in, Monday first; `null` where another month is. */
export function weeksOf(ms: number): (number | null)[][] {
  const day = new Date(ms);
  const first = new Date(day.getFullYear(), day.getMonth(), 1).getTime();
  const length = new Date(day.getFullYear(), day.getMonth() + 1, 0).getDate();
  const lead = weekdayOf(first);
  return Array.from({ length: Math.ceil((lead + length) / 7) }, (_, week) =>
    Array.from({ length: 7 }, (_, weekday) => {
      const at = week * 7 + weekday - lead;
      return at < 0 || at >= length ? null : plusDays(first, at);
    }),
  );
}
