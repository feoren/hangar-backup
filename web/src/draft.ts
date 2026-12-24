// A job form that is half filled when the session ends comes back after signing in again. The
// form keeps what was typed in `sessionStorage`, which only this tab sees and which goes with it.
// A job holds no secrets: folders or the name of an image's source, a name, times and how long
// backups stay.

import {
  diskId,
  KINDS,
  METHODS,
  type DiskId,
  type Hooks,
  type JobSettings,
  type Retention,
  type Schedule,
} from "./api";
import { field, list, number, oneOf, optional, text, type Check } from "./check";

type Typed = "enabled" | "excludes" | "image" | "hooks" | "onConnect";

/** What a job can back up: files, a whole disk, or the image of one large file. */
const CONTENTS = ["files", "disk", "image"] as const;
export type Content = (typeof CONTENTS)[number];

/** A disk as it was seen when it was chosen. */
export interface ChosenDisk {
  path: string;
  id: DiskId;
}

/** What the job form holds; the excluded patterns as typed, one per line. */
export interface JobDraft extends Omit<JobSettings, Typed> {
  excludes: string;
  content: Content;
  /** The file of an image as typed, `null` for everything else. */
  image: string | null;
  /** The whole disk, `null` until one is chosen and for everything else. */
  disk: ChosenDisk | null;
  hooks: Hooks;
  /** With the hours as typed; `null` when connecting a drive starts nothing. */
  connect: ConnectDraft | null;
  /** The name the form suggested from the first folder, `null` once somebody typed one. */
  suggested: string | null;
}

export interface ConnectDraft {
  volume: string;
  hours: string;
}

const PREFIX = "hangar-backup-draft-";

/** Where a draft belongs: a new job of a computer, or a job being changed. A new one for certain
 * folders has its own: whoever comes for them is not shown what was typed for others. */
export const draftOfNew = (deviceId: number, wanted: string[] = []) =>
  [`new-${String(deviceId)}`, ...wanted].join("\n");
export const draftOfJob = (jobId: number) => `job-${String(jobId)}`;

// Whether a form that goes away keeps its draft: only when the session ended under it.
let kept = false;

/** The session ended: the forms that close now keep what was typed. */
export function keepDrafts() {
  kept = true;
}

/** Signed in again or out on purpose: a form that closes from now on takes its draft along. */
export function releaseDrafts() {
  kept = false;
}

export const draftsKept = () => kept;

/** What a job backs up. That never changes. */
export const contentOf = ({ image }: Pick<JobSettings, "image">): Content =>
  image === undefined ? "files" : image.disk ? "disk" : "image";

/** The same fields in the same order every time, so two drafts compare as text. */
export function draftOf(settings: JobSettings, suggested: string | null): JobDraft {
  const { image } = settings;
  return {
    name: settings.name,
    suggested,
    method: settings.method,
    paths: settings.paths,
    excludes: settings.excludes.join("\n"),
    content: contentOf(settings),
    image: image && !image.disk ? image.source : null,
    disk: image?.disk ? { path: image.source, id: image.disk } : null,
    schedules: settings.schedules.map(({ kind, weekdays, minute }) => ({ kind, weekdays, minute })),
    retention: { keepLast: settings.retention.keepLast, keepDays: settings.retention.keepDays },
    hooks: { before: settings.hooks?.before ?? null, after: settings.hooks?.after ?? null },
    connect: settings.onConnect
      ? { volume: settings.onConnect.volume, hours: String(settings.onConnect.everyHours) }
      : null,
  };
}

const schedule: Check<Schedule> = (value) => ({
  kind: field(value, "kind", oneOf(KINDS)),
  weekdays: field(value, "weekdays", list(number)),
  minute: field(value, "minute", number),
});

const retention: Check<Retention> = (value) => ({
  keepLast: field(value, "keepLast", optional(number)),
  keepDays: field(value, "keepDays", optional(number)),
});

const hooks: Check<Hooks> = (value) => ({
  before: field(value, "before", optional(text)),
  after: field(value, "after", optional(text)),
});

const connect: Check<ConnectDraft> = (value) => ({
  volume: field(value, "volume", text),
  hours: field(value, "hours", text),
});

const chosenDisk: Check<ChosenDisk> = (value) => ({
  path: field(value, "path", text),
  id: field(value, "id", diskId),
});

const draft: Check<JobDraft> = (value) => ({
  name: field(value, "name", text),
  suggested: field(value, "suggested", optional(text)),
  method: field(value, "method", oneOf(METHODS)),
  paths: field(value, "paths", list(text)),
  excludes: field(value, "excludes", text),
  // A draft from before images had no such field: it was one of files.
  image: field(value, "image", optional(text)),
  // One from before whole disks says it with the image alone.
  content:
    field(value, "content", optional(oneOf(CONTENTS))) ??
    (field(value, "image", optional(text)) === null ? "files" : "image"),
  disk: field(value, "disk", optional(chosenDisk)),
  schedules: field(value, "schedules", list(schedule)),
  retention: field(value, "retention", retention),
  // A draft from before scripts had no such field either.
  hooks: field(value, "hooks", optional(hooks)) ?? { before: null, after: null },
  connect: field(value, "connect", optional(connect)),
});

// Whose drafts lie here, so nobody who signs in later in this tab gets to see them.
const OWNER = "hangar-backup-drafts-of";
let owner: string | null = null;

const draftNames = () => Object.keys(sessionStorage).filter((name) => name.startsWith(PREFIX));

/** `who` is signed in now: what somebody else typed in this tab is gone, also after a reload. */
export function draftsBelongTo(who: string) {
  owner = who;
  try {
    if (draftNames().length > 0 && sessionStorage.getItem(OWNER) !== who) forgetDrafts();
  } catch {
    // Nothing was kept then.
  }
}

/** `null` when there is none, or none this page can read. */
export function readDraft(place: string): JobDraft | null {
  try {
    const stored = sessionStorage.getItem(PREFIX + place);
    return stored === null ? null : draft(JSON.parse(stored));
  } catch {
    return null;
  }
}

/** Keeps `stored`, a draft as text, or nothing when it is just what the form started with. */
export function writeDraft(place: string, stored: string, start: string) {
  try {
    if (stored === start) {
      forgetDraft(place);
      return;
    }
    // First whose it is: a draft without that is thrown away.
    if (owner !== null) sessionStorage.setItem(OWNER, owner);
    sessionStorage.setItem(PREFIX + place, stored);
  } catch {
    // Without a place to keep it, a draft lasts as long as the form.
  }
}

export function forgetDraft(place: string) {
  try {
    sessionStorage.removeItem(PREFIX + place);
    if (draftNames().length === 0) sessionStorage.removeItem(OWNER);
  } catch {
    // Nothing was kept then.
  }
}

/** On signing out on purpose: no draft stays behind for whoever uses the tab next. */
export function forgetDrafts() {
  releaseDrafts();
  try {
    for (const name of [...draftNames(), OWNER]) sessionStorage.removeItem(name);
  } catch {
    // Nothing was kept then.
  }
}
