// What the patterns of a job leave out, by the same rules as the agent and the server (`pattern.rs` of
// the protocol): `*` stays in one name, `**` alone between slashes stands for any number of folders,
// `?` is one character. A pattern without a slash names something at any depth, one with a slash the
// whole path. Windows ignores case and takes both slashes. No regular expression: many `*` would
// make one very slow.

import type { JobSettings, Platform } from "./api";
import { lastName, parentOf } from "./paths";

/** A letter in one case as Windows compares names: only those that stand in pairs of one and one. */
function fold(letter: string): string {
  const upper = letter.toUpperCase();
  return Array.from(upper).length === 1 && upper.toLowerCase() === letter ? upper : letter;
}

/** As the device compares. */
export const comparable = (said: string, platform: Platform) =>
  platform === "windows" ? Array.from(said.replaceAll("\\", "/"), fold).join("") : said;

/** The characters of a name, or any number of folders. */
type Step = string[] | "folders";

function stepsOf(pattern: string): Step[] {
  const steps = pattern
    .split("/")
    .map((part): Step => (/^\*{2,}$/.test(part) ? "folders" : Array.from(part)));
  // At the end it is everything in the folder, and not the folder.
  if (steps.at(-1) === "folders") steps.splice(-1, 0, ["*"]);
  return steps;
}

/** A page asks for the same few patterns again and again. */
const kept = new Map<string, Step[]>();

function stepsFor(pattern: string): Step[] {
  const known = kept.get(pattern);
  if (known) return known;
  if (kept.size >= 1000) kept.clear();
  const steps = stepsOf(pattern);
  kept.set(pattern, steps);
  return steps;
}

/** Whether a pattern takes all of a name. Never goes back further than to the last `*`. */
function nameFits(pattern: string[], name: string[]): boolean {
  let [at, read] = [0, 0];
  let lastStar: { behind: number; from: number } | null = null;
  for (;;) {
    const sign = pattern[at];
    if (sign === "*") {
      at += 1;
      lastStar = { behind: at, from: read };
      continue;
    }
    const letter = name[read];
    if (letter === undefined) return sign === undefined;
    if (sign === "?" || sign === letter) {
      at += 1;
      read += 1;
      continue;
    }
    if (lastStar === null) return false;
    lastStar.from += 1;
    at = lastStar.behind;
    read = lastStar.from;
  }
}

/** Goes over the names once, with every place in the pattern they can have led to so far. */
function pathFits(steps: Step[], names: string[][]): boolean {
  // `**` can stand for no folder.
  const goOn = (places: Set<number>) => {
    for (const place of places) if (steps[place] === "folders") places.add(place + 1);
    return places;
  };
  let places = goOn(new Set([0]));
  for (const name of names) {
    const next = new Set<number>();
    for (const place of places) {
      const step = steps[place];
      if (step === "folders") next.add(place);
      else if (step !== undefined && nameFits(step, name)) next.add(place + 1);
    }
    places = goOn(next);
  }
  return places.has(steps.length);
}

/** Whether a pattern leaves out this very file or folder. */
export function hits(pattern: string, path: string, platform: Platform): boolean {
  if (pattern === "") return false;
  const [rule, whole] = [comparable(pattern, platform), comparable(path, platform)];
  if (!rule.includes("/")) return nameFits(Array.from(rule), Array.from(lastName(whole)));
  const names = whole.replace(/\/+$/, "").split("/");
  return pathFits(
    stepsFor(rule),
    names.map((name) => Array.from(name)),
  );
}

type Content = Pick<JobSettings, "paths" | "excludes">;

/** The path and the folders above it that the job walks through, the path last; empty for a path
 * the job is not about. */
function wayIn(path: string, { paths }: Content, platform: Platform): string[] {
  const tops = new Set(paths.map((top) => comparable(top, platform)));
  const way: string[] = [];
  for (let at: string | null = path; at !== null; at = parentOf(at)) {
    way.unshift(at);
    if (tops.has(comparable(at, platform))) return way;
  }
  return [];
}

export const samePattern = (one: string, other: string, platform: Platform) =>
  comparable(one, platform) === comparable(other, platform);

/** No pattern somebody writes means just this name; no letter, or `*a*` would seem to mean all. */
const ANY_NAME = "\u0001".repeat(40);

/**
 * Whether the job leaves out this file or folder: by a pattern for just this one, by one for just a
 * folder above, or by any other pattern, which nobody takes back without a look at it.
 */
export function leftOut(
  path: string,
  job: Content,
  platform: Platform,
): "itself" | "above" | "pattern" | null {
  const way = wayIn(path, job, platform);
  const isFor = (pattern: string) => way.find((at) => samePattern(pattern, at, platform));
  // One for everything in the folder leaves nothing of it either.
  const touched = [...way, `${path === "/" ? "" : path}/${ANY_NAME}`];
  const others = job.excludes.filter((pattern) => isFor(pattern) === undefined);
  if (way.length > 0 && others.some((pattern) => touched.some((at) => hits(pattern, at, platform))))
    return "pattern";
  const exact = job.excludes.map(isFor);
  if (exact.some((at) => at !== undefined && at !== path)) return "above";
  return exact.includes(path) ? "itself" : null;
}

/** Whether the job is about this path at all, whatever its patterns say. */
export const isInJob = (path: string, job: Content, platform: Platform) =>
  wayIn(path, job, platform).length > 0;

/** Whether the job takes the path along, as far as its folders and patterns say. */
export const takesAlong = (path: string, job: Content, platform: Platform) =>
  isInJob(path, job, platform) && leftOut(path, job, platform) === null;
