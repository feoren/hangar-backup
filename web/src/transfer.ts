// The same job on another computer: which folder there is the one that is meant, and whether it is
// there. Nothing here makes a folder; what is not there is named and left out.

import { browse, type Device, type Job, type JobSettings, type Platform } from "./api";
import { comparable } from "./exclude";
import { homeAbove, isSameFolder, meet } from "./move";
import { isBelow, lastName, parentOf } from "./paths";
import type { KnownFolder, Suggestions } from "./suggestions";

/** A computer with the folders it named, if it did. */
export interface Side {
  platform: Platform;
  known: Suggestions | null;
}

const inOneCase = (name: string) => name.toLowerCase();

const usersOf = (folders: KnownFolder[]) => [
  ...new Map(folders.map(({ user }) => [inOneCase(user), user])).values(),
];

/** Who is meant over there: the person of the same name, else the only one, when there is only one
 * here as well. */
function personThere(user: string, from: Side, to: Side): string | null {
  const [here, there] = [usersOf(from.known?.folders ?? []), usersOf(to.known?.folders ?? [])];
  const twin = there.find((other) => inOneCase(other) === inOneCase(user));
  if (twin !== undefined) return twin;
  return there.length === 1 && here.length <= 1 ? (there[0] ?? null) : null;
}

function homeThere(person: string, to: Side): string | null {
  const own = (to.known?.folders ?? []).filter(({ user }) => user === person);
  const homes = own.flatMap(({ path }) => homeAbove(path, to.platform) ?? []);
  return homes[0] ?? null;
}

const inside = (path: string, folder: string, platform: Platform) =>
  isBelow(comparable(path, platform), comparable(folder, platform)) ||
  isSameFolder(path, folder, platform);

/** What `path` is called when `from` is called `to`. */
const renamed = (path: string, from: string, to: string) =>
  `${to.replace(/\/$/, "")}${path.slice(from.replace(/\/$/, "").length)}` || "/";

/**
 * Where the same thing usually lies on another computer: the documents of a person in the documents of
 * that person, everything else in the folder of a person in the one there, and the rest at the same
 * place, as long as the systems are the same. `null` when nobody can tell.
 */
export function counterpart(path: string, from: Side, to: Side): string | null {
  const home = homeAbove(path, from.platform);
  const usual = (from.known?.folders ?? [])
    .filter((folder) => inside(path, folder.path, from.platform))
    .sort((one, other) => other.path.length - one.path.length)[0];
  // No one's folder: a drive, a share, a folder of the system.
  if (!usual && home === null) return from.platform === to.platform ? path : null;
  // Nothing is known of the people there, so only the very same place can be looked at.
  if (!to.known || to.known.folders.length === 0)
    return from.platform === to.platform ? path : null;
  const person = personThere(usual?.user ?? lastName(home ?? path), from, to);
  if (person === null) return null;
  // One browser is not another: only the same one at its usual place counts.
  if (usual && usual.kind !== "browser") {
    const twin = to.known.folders.find(({ kind, user }) => kind === usual.kind && user === person);
    if (twin) return renamed(path, usual.path, twin.path);
  }
  const there = homeThere(person, to);
  return home !== null && there !== null && from.platform === to.platform
    ? renamed(path, home, there)
    : null;
}

export type Presence = "there" | "missing" | "silent";

/** Looks on the computer itself. A folder tells what is in it; a file is only named by its folder. */
export async function lookFor(device: number, path: string, platform: Platform): Promise<Presence> {
  const itself = await browse(device, path);
  if (itself.ok) return "there";
  // Only its own word that it cannot list this says something about the path.
  if (itself.error !== "not_listed") return "silent";
  const above = await browse(device, parentOf(path));
  if (!above.ok) return above.error === "not_listed" ? "missing" : "silent";
  return above.value.entries.some((entry) => isSameFolder(entry.path, path, platform))
    ? "there"
    : "missing";
}

/** One path of the job and what becomes of it on one computer. */
export interface Row {
  from: string;
  /** `null` when nobody can tell which folder is meant. */
  to: string | null;
  there: boolean;
}

/** What is backed up there: each path once, and none that lies in another. */
export function pathsOf(rows: Row[], platform: Platform): string[] {
  const all = rows.flatMap(({ to, there }) => (to !== null && there ? [to] : []));
  return all.filter((path, index) =>
    all.every(
      (other, at) =>
        at === index ||
        !meet(path, other, platform) ||
        // Of two that are the same the first stays, of two in each other the outer one.
        (isSameFolder(path, other, platform) ? index < at : other.length > path.length),
    ),
  );
}

/** A pattern that names a place and not only a name or an ending. */
const namesPlace = (pattern: string, platform: Platform) =>
  /^(\/|[A-Za-z]:)/.test(comparable(pattern, platform));

/**
 * The exceptions for there: those for a place follow their folder, those without a place stay as they
 * are. `lost` are the ones that say nothing over there.
 */
export function excludesThere(
  excludes: string[],
  rows: Row[],
  from: Platform,
  to: Side,
): { excludes: string[]; lost: string[] } {
  const lost: string[] = [];
  // Windows takes both slashes, the others only this one.
  const slashed = (pattern: string) =>
    from === "windows" ? pattern.replaceAll("\\", "/") : pattern;
  const moved = excludes.flatMap((pattern) => {
    if (!namesPlace(pattern, from)) return slashed(pattern);
    const row = rows
      .filter((one) => inside(pattern, one.from, from))
      .sort((one, other) => other.from.length - one.from.length)[0];
    if (row) {
      return row.to !== null && row.there ? renamed(slashed(pattern), row.from, row.to) : [];
    }
    if (from === to.platform) return pattern;
    lost.push(pattern);
    return [];
  });
  // What is not worth a backup in the folders over there, such as the cache of a browser.
  const paths = pathsOf(rows, to.platform);
  const usual = (to.known?.folders ?? [])
    .filter(({ path }) => paths.includes(path))
    .flatMap(({ exclude }) => exclude);
  return { excludes: [...new Set([...moved, ...usual])], lost };
}

/** The job for there. Scripts and the drive that starts it belong to the computer they are on. */
export function settingsThere(
  { name, method, schedules, retention, excludes }: JobSettings,
  rows: Row[],
  from: Platform,
  to: Side,
): JobSettings {
  return {
    name,
    enabled: true,
    method,
    schedules,
    retention,
    paths: pathsOf(rows, to.platform),
    excludes: excludesThere(excludes, rows, from, to).excludes,
  };
}

/** Whether somebody has done this before: a job of the same name is there. */
export const hasNamesake = (name: string, device: Device, jobs: Job[]) =>
  jobs.some((job) => job.deviceId === device.id && inOneCase(job.name) === inOneCase(name));
