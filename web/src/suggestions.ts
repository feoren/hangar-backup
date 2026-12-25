// What a device says about its usual folders and its drives (ADR 0007 part B,
// crates/hangar-backup-protocol/src/ease.rs), and what a job makes of it.

import {
  get,
  MOST_HOURS,
  nothing,
  query,
  send,
  type Device,
  type Job,
  type JobSettings,
} from "./api";
import { flag, list, number, object, oneOf, optional, text as string } from "./check";
import { takesAlong } from "./exclude";
import { isBelow, lastName, plain, shownPath } from "./paths";
import { text } from "./text";
import * as wire from "./wire";

export const FOLDER_KINDS = wire.FolderKind;
export type FolderKind = (typeof FOLDER_KINDS)[number];

interface Place {
  path: string;
  /** A job that is on takes it along. */
  covered: boolean;
  /** Nobody wants to hear that it is not backed up. */
  hidden: boolean;
}

export interface KnownFolder extends Place {
  kind: FolderKind;
  user: string;
  /** Patterns for what is not worth a backup in it, such as the cache of a browser. */
  exclude: string[];
}

export interface KnownDrive extends Place {
  label: string | null;
  /** Stays the same when the drive gets another letter; `null` when the system tells none. */
  volume: string | null;
  removable: boolean;
  system: boolean;
  size: number;
  free: number;
}

export interface Suggestions {
  seenMs: number;
  folders: KnownFolder[];
  drives: KnownDrive[];
}

const place = object<Pick<wire.SuggestedDrive, "path" | "covered" | "hidden">, Place>((value) => ({
  path: value("path", string),
  covered: value("covered", flag),
  hidden: value("hidden", flag),
}));

const suggestions = object<wire.Suggestions, Suggestions>((value) => ({
  seenMs: value("seen_ms", number),
  folders: value(
    "folders",
    list(
      object<wire.SuggestedFolder, KnownFolder>((folder) => ({
        ...folder.all(place),
        kind: folder("kind", oneOf(FOLDER_KINDS)),
        user: folder("user", string),
        exclude: folder("exclude", list(string)),
      })),
    ),
  ),
  drives: value(
    "drives",
    list(
      object<wire.SuggestedDrive, KnownDrive>((drive) => ({
        ...drive.all(place),
        label: drive("label", optional(string)),
        volume: drive("volume", optional(string)),
        removable: drive("removable", flag),
        system: drive("system", flag),
        size: drive("size", number),
        free: drive("free", number),
      })),
    ),
  ),
}));

const address = (device: number) => `/devices/${String(device)}/suggestions`;

/** What the device said last; error `never` when it never did. */
export const fetchSuggestions = (device: number) => get(address(device), suggestions);

/** Asks the device now. */
export const lookAgain = (device: number) => send("POST", address(device), {}, suggestions);

/** Paths nobody wants to hear of any more, or wants to again; the others stay as they are. */
export const changeHidden = (device: number, change: Partial<wire.HiddenSuggestions>) =>
  send("PUT", `${address(device)}/hidden`, change, nothing);

// Names

const severalUsers = (folders: KnownFolder[]) => new Set(folders.map(({ user }) => user)).size > 1;

const withUser = (name: string, { user }: KnownFolder, folders: KnownFolder[]) =>
  severalUsers(folders) ? text("place.of", { place: name, user: plain(user) }) : name;

/** "Documents", or "Documents (Mia)" where there is more than one person. */
export const folderName = (folder: KnownFolder, folders: KnownFolder[]) =>
  withUser(text(`place.${folder.kind}`), folder, folders);

/** Its label with the letter or the place it has now, or that alone. */
export function driveName({ label, path }: KnownDrive, platform: Device["platform"]): string {
  const shown = shownPath(path, platform);
  return label === null ? shown : text("place.of", { place: plain(label), user: shown });
}

const LONGEST_NAME = 100;

/** What a job with these paths is called until somebody types a name; empty without a path. */
export function suggestedName(
  paths: string[],
  known: Suggestions | null,
  platform: Device["platform"],
): string {
  const folders = known?.folders ?? [];
  const [first, ...others] = paths;
  if (first === undefined) return "";
  const usual = (path: string) => folders.find((folder) => folder.path === path);
  if (others.length > 0 && paths.every((path) => usual(path))) return text("place.several");
  const folder = usual(first);
  const drive = known?.drives.find(({ path }) => path === first);
  const name = folder
    ? withUser(
        text(folder.kind === "browser" ? "place.browser.name" : `place.${folder.kind}`),
        folder,
        folders,
      )
    : plain(drive?.label ?? "") || shownPath(lastName(first), platform);
  return Array.from(name).slice(0, LONGEST_NAME).join("");
}

// Presets

const USUAL: readonly FolderKind[] = ["documents", "pictures", "desktop"];

/** What a new job starts with: what most people would miss and no job has yet, not even one that is
 * off for now. */
export const usualPaths = (known: Suggestions | null, resting: (path: string) => boolean) =>
  (known?.folders ?? [])
    .filter(({ kind, covered, hidden }) => USUAL.includes(kind) && !covered && !hidden)
    .map(({ path }) => path)
    .filter((path) => !resting(path));

/** The job that is off for now and would take this folder along: the server only counts those that
 * are on. */
export const restingJob = (path: string, jobs: Job[], platform: Device["platform"]) =>
  jobs.find((job) => !job.enabled && !job.image && takesAlong(path, job, platform));

/** Which job a folder waits for, in words. */
export const restingText = ({ name, held }: Job) =>
  text(held === undefined ? "unprotected.paused" : "unprotected.held", { name });

const lines = (typed: string) => typed.split("\n").filter((line) => line.trim() !== "");

/** The patterns that belong to the chosen folders come and go with them; typed ones stay. */
export function excludesFor(
  typed: string,
  before: string[],
  after: string[],
  known: Suggestions | null,
): string {
  const patterns = (paths: string[]) =>
    (known?.folders ?? [])
      .filter(({ path }) => paths.includes(path))
      .flatMap(({ exclude }) => exclude);
  const [old, wanted] = [patterns(before), patterns(after)];
  const gone = old.filter((pattern) => !wanted.includes(pattern));
  const come = wanted.filter((pattern) => !old.includes(pattern));
  if (gone.length === 0 && come.length === 0) return typed;
  const kept = lines(typed).filter((line) => !gone.includes(line.trim()));
  return [...kept, ...come.filter((pattern) => !kept.includes(pattern))].join("\n");
}

/** A new job for these folders, with a name and what is better left out of them. */
export const presetOf = (
  settings: JobSettings,
  paths: string[],
  known: Suggestions | null,
  platform: Device["platform"],
): JobSettings => ({
  ...settings,
  paths,
  excludes: lines(excludesFor(settings.excludes.join("\n"), [], paths, known)),
  name: suggestedName(paths, known, platform),
});

// Drives

/** The drive a path is on: the innermost one, for systems that hang one into another. */
const driveOf = (path: string, drives: KnownDrive[]) =>
  drives
    .filter((drive) => path === drive.path || isBelow(path, drive.path))
    .sort((one, other) => other.path.length - one.path.length)[0];

/** The one drive that holds all of these and can start a backup when it is connected. */
export function startingDrive(paths: string[], known: Suggestions | null): KnownDrive | null {
  const [first, ...others] = paths.map((path) => driveOf(path, known?.drives ?? []));
  if (!first || first.system || first.volume === null) return null;
  return others.every((drive) => drive === first) ? first : null;
}

/** Hours as typed, or `null` for what the server would refuse. */
export function hoursOf(typed: string): number | null {
  const hours = /^\d{1,3}$/.test(typed.trim()) ? Number(typed) : 0;
  return hours >= 1 && hours <= MOST_HOURS ? hours : null;
}

// Large folders

export interface LargeItem {
  path: string;
  isFolder: boolean;
  bytes: number;
  files: number;
}

export interface LargeFolders {
  /** The largest first, at most `MOST_LARGE`. */
  items: LargeItem[];
  totalBytes: number;
}

export const MOST_LARGE = 50;

/** What takes most room in the newest backup of a job, directly in a folder of it. */
export const fetchLarge = (job: number, path: string | null) =>
  get(
    `/jobs/${String(job)}/large${query({ path })}`,
    object<wire.LargeFolders, LargeFolders>((value) => ({
      items: value(
        "items",
        list(
          object<wire.LargeItem, LargeItem>((item) => ({
            path: item("path", string),
            isFolder: item("is_folder", flag),
            bytes: item("bytes", number),
            files: item("files", number),
          })),
        ),
      ),
      totalBytes: value("total_bytes", number),
    })),
  );

/**
 * The pattern that leaves out just this file or folder: its whole path. `null` when no pattern can,
 * since `*` and `?` stand for other signs and a line loses what is around it.
 */
export const patternFor = (path: string) =>
  /[*?\r\n]/.test(path) || path.trim() !== path ? null : path;
