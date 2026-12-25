// What the page for moving to a new computer proposes: the folder of the person, and what it is
// called over there.

import type { BrowseEntry, Job, Platform } from "./api";
import { lastName } from "./paths";

const HOME: Record<Platform, RegExp> = {
  windows: /^[A-Za-z]:\/Users\/[^/]+(?=\/|$)/i,
  macos: /^\/Users\/[^/]+(?=\/|$)/,
  linux: /^\/home\/[^/]+(?=\/|$)/,
};

/** Folders beside those of the people that belong to nobody. */
const NOBODY = new Set([
  "public",
  "default",
  "default user",
  "all users",
  "defaultaccount",
  "defaultuser0",
  "wdagutilityaccount",
  "shared",
  "guest",
  "lost+found",
]);

/** The folder of the person most of the jobs are about; `null` when none lies in one. */
export function homeOf(jobs: Pick<Job, "paths">[], platform: Platform): string | null {
  const seen = new Map<string, number>();
  for (const path of jobs.flatMap((job) => job.paths)) {
    const home = HOME[platform].exec(path)?.[0];
    if (home !== undefined) seen.set(home, (seen.get(home) ?? 0) + 1);
  }
  const [first] = [...seen].sort(([, one], [, other]) => other - one);
  return first?.[0] ?? null;
}

/** The folder of a person that a path is or lies in, if any. */
export const homeAbove = (path: string, platform: Platform): string | null =>
  HOME[platform].exec(path)?.[0] ?? null;

const same = (one: string, other: string, platform: Platform) =>
  platform === "linux" ? one === other : one.toLowerCase() === other.toLowerCase();

/**
 * The folder over there, from what lies beside the folders of the people: the one with the same
 * name, else the only other one. `null` when that is not clear.
 */
export function homeThere(home: string, entries: BrowseEntry[], platform: Platform): string | null {
  const people = entries.filter(
    ({ name, isFolder }) => isFolder && !name.startsWith(".") && !NOBODY.has(name.toLowerCase()),
  );
  const twin = people.find(({ name }) => same(name, lastName(home), platform));
  if (twin) return home;
  const [only, ...others] = people;
  return only && others.length === 0 ? only.path : null;
}

/** The names a path is made of, as the server compares them: Windows does not tell upper and lower
 * case apart. */
const namesOf = (path: string, platform: Platform) =>
  (platform === "windows" ? path.toLowerCase() : path).replace(/\/+$/, "").split("/");

const begins = (names: string[], start: string[]) =>
  start.every((name, index) => names[index] === name);

/** Whether two folders are one, or one lies in the other. */
export function meet(one: string, other: string, platform: Platform): boolean {
  const [these, those] = [namesOf(one, platform), namesOf(other, platform)];
  return begins(these, those) || begins(those, these);
}

export const isSameFolder = (one: string, other: string, platform: Platform) =>
  namesOf(one, platform).join("/") === namesOf(other, platform).join("/");

/** Whether something of the jobs lies in the folder that has another name there, or around it. */
export const concerns = (jobs: Pick<Job, "paths">[], folder: string, platform: Platform) =>
  jobs.some((job) => job.paths.some((path) => meet(path, folder, platform)));

const ABOVE: Record<Platform, RegExp> = {
  windows: /^c:(\/users)?\/?$/i,
  macos: /^\/(Users\/?)?$/,
  linux: /^\/(home\/?)?$/,
};

/** Whether a job takes the folders of all people at once: its paths name none of them. */
export const isAboveHomes = (jobs: Pick<Job, "paths">[], platform: Platform) =>
  jobs.some((job) => job.paths.some((path) => ABOVE[platform].test(path)));
