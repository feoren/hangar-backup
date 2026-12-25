// What lies in folders of a computer right now: how much a backup of them would take, and whether
// all of a folder is in a backup before somebody deletes it (measure.rs of the protocol).

import { keepSnapshot, send, type Answer } from "./api";
import { flag, list, number, object, oneOf, optional, text } from "./check";
import * as wire from "./wire";

export interface GroupSize {
  id: string;
  files: number;
  bytes: number;
}

export interface Measured {
  /** What would be backed up, with every group still in it. */
  files: number;
  bytes: number;
  unreadable: number;
  /** There was not enough time: all numbers are at least so large. */
  partial: boolean;
  groups: GroupSize[];
  /** How fast the computer sent new data lately; `null` when nobody knows. */
  bytesPerSecond: number | null;
}

const measured = object<wire.MeasureAnswer, Measured>((value) => ({
  files: value("files", number),
  bytes: value("bytes", number),
  unreadable: value("unreadable", number),
  partial: value("partial", flag),
  groups: value(
    "groups",
    list(
      object<wire.GroupSize, GroupSize>((group) => ({
        id: group("id", text),
        files: group("files", number),
        bytes: group("bytes", number),
      })),
    ),
  ),
  bytesPerSecond: value("bytes_per_second", optional(number)),
}));

export type MeasureRequest = Required<wire.MeasureRequest>;

export const measure = (device: number, request: MeasureRequest) =>
  send("POST", `/devices/${String(device)}/measure`, request, measured);

/** What is left when these groups are left out. A file may be in two of them, so it is never less
 * than nothing. */
export function without({ files, bytes, groups }: Measured, left: readonly string[]) {
  const out = groups.filter(({ id }) => left.includes(id));
  const less = (all: number, field: "files" | "bytes") =>
    Math.max(
      0,
      out.reduce((rest, group) => rest - group[field], all),
    );
  return { files: less(files, "files"), bytes: less(bytes, "bytes") };
}

const WHYS = wire.UncoveredWhy;

export interface Uncovered {
  path: string;
  size: number;
  why: (typeof WHYS)[number];
}

export interface CoveringBackup {
  id: number;
  jobId: number;
  jobName: string;
  backedUpAt: number;
  /** It has a name already, and no rule deletes it. */
  kept: boolean;
}

export interface Cover {
  files: number;
  bytes: number;
  covered: number;
  unreadable: number;
  partial: boolean;
  /** Only the first ones. */
  uncovered: Uncovered[];
  backups: CoveringBackup[];
}

const cover = object<wire.CoverAnswer, Cover>((value) => ({
  files: value("files", number),
  bytes: value("bytes", number),
  covered: value("covered", number),
  unreadable: value("unreadable", number),
  partial: value("partial", flag),
  uncovered: value(
    "uncovered",
    list(
      object<wire.Uncovered, Uncovered>((one) => ({
        path: one("path", text),
        size: one("size", number),
        why: one("why", oneOf(WHYS)),
      })),
    ),
  ),
  backups: value(
    "snapshots",
    list(
      object<wire.CoveringSnapshot, CoveringBackup>((one) => ({
        id: one("snapshot_id", number),
        jobId: one("job_id", number),
        jobName: one("job_name", text),
        backedUpAt: one("backed_up_at", number),
        kept: one("kept", flag),
      })),
    ),
  ),
}));

export const fetchCover = (device: number, path: string) =>
  send("POST", `/devices/${String(device)}/cover`, { path }, cover);

export type Verdict = "all" | "missing" | "unsure" | "empty";

/**
 * Whether a folder may go. "All" only when nothing speaks against it: whoever reads it deletes the
 * files. What was not looked at to the end proves neither that all is there nor that some is not.
 */
export function verdictOf({
  files,
  covered,
  unreadable,
  partial,
  uncovered,
  backups,
}: Cover): Verdict {
  if (partial) return "unsure";
  if (uncovered.some(({ why }) => why !== "unreadable")) return "missing";
  if (unreadable > 0 || uncovered.length > 0) return "unsure";
  if (covered < files) return "missing";
  if (files === 0) return "empty";
  return backups.length > 0 ? "all" : "unsure";
}

/** The backups a rule could still delete, though they are all there is of the files. */
export const toKeep = ({ backups }: Cover) => backups.filter(({ kept }) => !kept);

/** How many are not backed up or not readable beyond those the answer names. `files` counts only
 * what could be read, and the names hold both. */
export function notNamed({ files, covered, unreadable, uncovered }: Cover) {
  const closed = uncovered.filter(({ why }) => why === "unreadable").length;
  const open = uncovered.length - closed;
  return Math.max(0, files - covered - open) + Math.max(0, unreadable - closed);
}

/** Gives each a name, one after the other. `kept` hears of each: what went before an error stays. */
export async function keepAll(
  backups: CoveringBackup[],
  label: string,
  kept: (id: number) => void,
): Promise<Answer<null>> {
  for (const { id } of backups) {
    const answer = await keepSnapshot(id, label);
    if (!answer.ok) return answer;
    kept(id);
  }
  return { ok: true, value: null };
}
