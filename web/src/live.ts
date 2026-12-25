// How far a running backup is, how fast it goes and how long it still takes. What the server heard
// from the device (`expected.heardMs`) tells the time, not when somebody asked for it: two answers
// about the same moment are one.

import type { Run } from "./api";
import { roughTime, share } from "./format";

type Running = Pick<Run, "stats" | "image" | "expected" | "held">;

/** How far a run was at one moment. */
export interface Sample {
  heardMs: number;
  done: number;
}

/** What the run went through and all it will; an image is read, files are gone through. */
function wayOf({ image, stats, expected }: Running) {
  if (expected === undefined) return null;
  const done = image ? stats.bytesRead : stats.bytes;
  return expected.bytes > 0
    ? { done, total: expected.bytes }
    : { done: stats.files, total: expected.files };
}

/** Never all of it: what runs is not done, and more may have come since it was counted. */
const MOST = 0.99;

/** From 0 to 0.99, or `null` when nobody knows how much there is. */
export function partOf(run: Running): number | null {
  const way = wayOf(run);
  return way === null || way.total <= 0 ? null : Math.min(MOST, Math.max(0, way.done / way.total));
}

/** Of everything that runs, for the tab of the overview; `null` as soon as one cannot say it. */
export function partOfAll(runs: Running[]): number | null {
  if (runs.length === 0) return null;
  let [done, total] = [0, 0];
  for (const run of runs) {
    const part = partOf(run);
    if (part === null || run.expected === undefined) return null;
    // At least a byte, so that one of empty files counts too.
    const size = Math.max(1, run.expected.bytes);
    done += part * size;
    total += size;
  }
  return Math.min(MOST, done / total);
}

/** "42 %" for the tab of the browser. */
export const tabOf = (runs: Running[]) => {
  const part = partOfAll(runs);
  return part === null ? null : share(part);
};

/** The speed is what went through in the last two minutes: a short stop does not show at once. */
const WINDOW_MS = 120_000;
/** Less says nothing yet. */
const LEAST_SAMPLES = 4;
const LEAST_MS = 20_000;
/** The device has not said anything for so long: how fast it is now, nobody knows. */
const SILENT_MS = 60_000;
/** The two halves of the window may differ by that much, else the end cannot be told. */
const STEADY = 2.5;

/** With what the run says now. Starts again after a pause and when another count begins. */
export function withSample(samples: Sample[], run: Running): Sample[] {
  const way = wayOf(run);
  if (run.held || way === null || run.expected === undefined || run.expected.bytes <= 0) return [];
  const now = { heardMs: run.expected.heardMs, done: way.done };
  const last = samples.at(-1);
  if (last === undefined) return [now];
  if (now.heardMs === last.heardMs) return samples;
  if (now.heardMs < last.heardMs || now.done < last.done) return [now];
  return [...samples, now].filter(({ heardMs }) => heardMs >= now.heardMs - WINDOW_MS);
}

function speedBetween(from: Sample | undefined, to: Sample | undefined): number | null {
  if (!from || !to || to.heardMs <= from.heardMs) return null;
  return ((to.done - from.done) * 1000) / (to.heardMs - from.heardMs);
}

export interface Pace {
  /** Bytes a second. */
  speed: number;
  /** Seconds that are left, or `null` while that would be a guess. */
  left: number | null;
}

/** `null` until the device has said enough. */
export function paceOf(samples: Sample[], run: Running, nowMs: number): Pace | null {
  const way = wayOf(run);
  const [first, last] = [samples[0], samples.at(-1)];
  if (way === null || !first || !last) return null;
  const enough = samples.length >= LEAST_SAMPLES && last.heardMs - first.heardMs >= LEAST_MS;
  const speed = speedBetween(first, last);
  if (!enough || speed === null || nowMs - last.heardMs > SILENT_MS) return null;
  const middle = samples[Math.floor(samples.length / 2)];
  const [before, since] = [speedBetween(first, middle) ?? 0, speedBetween(middle, last) ?? 0];
  const steady = Math.min(before, since) * STEADY >= Math.max(before, since);
  const missing = way.total - way.done;
  return { speed, left: speed > 0 && steady && missing > 0 ? missing / speed : null };
}

/** The way of each run as far as this page has seen it, so going from the overview to the page of a
 * run does not begin again. Asking twice about the same moment changes nothing. */
const seen = new Map<number, Sample[]>();
const MOST_RUNS = 50;

export function followed(run: Run): Sample[] {
  const samples = withSample(seen.get(run.id) ?? [], run);
  if (!seen.has(run.id) && seen.size >= MOST_RUNS) seen.clear();
  seen.set(run.id, samples);
  return samples;
}

/** For a test, which begins where nothing has run yet. */
export const forgetRuns = () => {
  seen.clear();
};

/** "about 5 minutes", without the words around it. */
export const leftText = ({ left }: Pace) => (left === null ? null : roughTime(left));
