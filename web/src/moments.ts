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

/** Where looking back begins. */
export const NO_MOMENTS: Moments = { runs: [], before: null, since: Infinity };

/** Newest first, each once. */
const inOrder = (runs: Run[]) =>
  [...new Map(runs.map((run) => [run.id, run])).values()].sort(
    (one, other) => other.startedAt - one.startedAt,
  );

/** One page more, further back. */
export async function olderMoments(job: number, known: Moments): Promise<Answer<Moments>> {
  const answer = await fetchRuns({ job, before: known.before });
  if (!answer.ok) return answer;
  const page = answer.value;
  return {
    ok: true,
    value: {
      runs: inOrder([...known.runs, ...page.filter(({ restorable }) => restorable)]),
      before: page.length < RUNS_PER_PAGE ? null : (page.at(-1)?.id ?? null),
      since: page.reduce((first, { startedAt }) => Math.min(first, startedAt), known.since),
    },
  };
}

/** Looks at no more than this many pages for the backup that is open. */
const MOST_PAGES = 20;

/** Back to the open backup at least, so the ones right before and after it are among them. What
 * cannot be loaded is left out: this one can still be browsed. */
export async function momentsAround(run: Run, start = NO_MOMENTS): Promise<Moments> {
  let known = start;
  for (let page = 0; page < MOST_PAGES; page += 1) {
    const answer = await olderMoments(run.jobId, known);
    if (!answer.ok) break;
    known = answer.value;
    const at = known.runs.findIndex(({ id }) => id === run.id);
    // With the one before it, or the arrow would end here.
    if ((at >= 0 && at < known.runs.length - 1) || known.before === null) break;
  }
  if (known.runs.some(({ id }) => id === run.id)) return known;
  const runs = inOrder([...known.runs, run]);
  return { ...known, runs, since: Math.min(known.since, run.startedAt) };
}

/** The timeline goes back this far: at one an hour, some three months. */
const MOST_ON_LINE = 40;

/** The backups of the job that is looked at, kept from one to the next, so that going through them
 * does not ask for all of them again and again. */
export class MomentBook {
  #job: number | null = null;
  #known = NO_MOMENTS;

  async around(run: Run): Promise<Moments> {
    if (this.#job !== run.jobId) {
      this.#job = run.jobId;
      this.#known = NO_MOMENTS;
    }
    const { runs, before } = this.#known;
    const at = runs.findIndex(({ id }) => id === run.id);
    if (at >= 0 && (at < runs.length - 1 || before === null)) return this.#known;
    const [newest] = runs;
    const isNewer = newest !== undefined && run.startedAt > newest.startedAt;
    const found = await momentsAround(run, isNewer ? NO_MOMENTS : this.#known);
    return this.#keep(run.jobId, found);
  }

  /** Everything the timeline shows, as long as somebody waits for it. */
  async all(job: number, waits: () => boolean): Promise<Moments> {
    let known = this.#known;
    for (let page = 0; page < MOST_ON_LINE && known.before !== null && waits(); page += 1) {
      const answer = await olderMoments(job, known);
      if (!answer.ok) break;
      known = answer.value;
    }
    return this.#keep(job, known);
  }

  #keep(job: number, found: Moments): Moments {
    // Meanwhile somebody may look at another job.
    if (this.#job !== job) return found;
    const known = this.#known;
    const [newest] = known.runs;
    // With a gap between them, what was known before cannot be joined to what was found.
    const apart = found.before !== null && newest !== undefined && found.before > newest.id;
    this.#known = apart
      ? found
      : {
          runs: inOrder([...known.runs, ...found.runs]),
          before: known === NO_MOMENTS ? found.before : further(known.before, found.before),
          since: Math.min(known.since, found.since),
        };
    return this.#known;
  }
}

const further = (one: number | null, other: number | null) =>
  one === null || other === null ? null : Math.min(one, other);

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
