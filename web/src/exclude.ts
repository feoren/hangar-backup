// What the patterns of a job leave out, by the same rules as the agent (agent/src/exclude.rs): `*`
// stays in one name, `**` alone between slashes crosses folders, `?` is one byte. A pattern without
// a slash names something at any depth, one with a slash the whole path. Windows ignores the case
// of A to Z and takes both slashes. No regular expression: many `*` would make one very slow.

import type { JobSettings, Platform } from "./api";
import { lastName, parentOf } from "./paths";

const SLASH = 47;
const STAR = 42;
const QUESTION = 63;

/** `prefix` is `**` + `/` at the start, `middle` the same between slashes, `suffix` at the end. */
type Token = number | "any" | "star" | "prefix" | "middle" | "suffix";

const bytesOf = (said: string) => new TextEncoder().encode(said);

/** As the device compares. */
export const comparable = (said: string, platform: Platform) =>
  platform === "windows"
    ? said.replaceAll("\\", "/").replace(/[A-Z]/g, (letter) => letter.toLowerCase())
    : said;

function tokensOf(pattern: string): Token[] {
  const signs = bytesOf(pattern);
  const tokens: Token[] = [];
  let at = 0;
  for (let sign = signs[at]; sign !== undefined; sign = signs[at]) {
    if (sign !== STAR) {
      tokens.push(sign === QUESTION ? "any" : sign);
      at += 1;
      continue;
    }
    const start = at;
    while (signs[at] === STAR) at += 1;
    const next = signs[at];
    const alone =
      (start === 0 || signs[start - 1] === SLASH) && (next === undefined || next === SLASH);
    if (at - start < 2 || !alone) {
      tokens.push("star");
      continue;
    }
    // The slash after it belongs to it, and so does the one before.
    if (next !== undefined) at += 1;
    const before = tokens.pop();
    if (before === undefined || before === "prefix") tokens.push("prefix");
    else tokens.push(next === undefined ? "suffix" : "middle");
  }
  return tokens;
}

/** A page asks for the same few patterns again and again. */
const kept = new Map<string, Token[]>();

function tokensFor(pattern: string): Token[] {
  const known = kept.get(pattern);
  if (known) return known;
  if (kept.size >= 1000) kept.clear();
  const tokens = tokensOf(pattern);
  kept.set(pattern, tokens);
  return tokens;
}

/** All places in `signs` a token can lead to from `from`. */
function* step(token: Token, signs: Uint8Array, from: number): Generator<number> {
  const sign = signs[from];
  if (typeof token === "number") {
    if (sign === token) yield from + 1;
    return;
  }
  switch (token) {
    case "any":
      if (sign !== undefined && sign !== SLASH) yield from + 1;
      return;
    case "star":
      yield from;
      for (let at = from; at < signs.length && signs[at] !== SLASH; at += 1) yield at + 1;
      return;
    case "prefix":
      yield from;
      for (let at = from; at < signs.length; at += 1) if (signs[at] === SLASH) yield at + 1;
      return;
    case "middle":
      if (sign !== SLASH) return;
      for (let at = from; at < signs.length; at += 1) if (signs[at] === SLASH) yield at + 1;
      return;
    case "suffix":
      if (sign === SLASH) yield signs.length;
  }
}

function fits(tokens: Token[], said: string): boolean {
  // `**` alone is everything.
  if (tokens.length === 1 && tokens[0] === "prefix") return true;
  const signs = bytesOf(said);
  let places = new Set([0]);
  for (const token of tokens) {
    const next = new Set<number>();
    for (const from of places)
      for (const at of step(token, signs, from)) {
        // An earlier place has led to this one already, and so to all that follow from it.
        if (token === "star" && at > from && next.has(at)) break;
        next.add(at);
      }
    places = next;
  }
  return places.has(signs.length);
}

/** Whether a pattern leaves out this very file or folder. */
export function hits(pattern: string, path: string, platform: Platform): boolean {
  if (pattern === "") return false;
  const [rule, whole] = [comparable(pattern, platform), comparable(path, platform)];
  return fits(tokensFor(rule), rule.includes("/") ? whole : lastName(whole));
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
