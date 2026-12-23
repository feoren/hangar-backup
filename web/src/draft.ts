// A job form that is half filled when the session ends comes back after signing in again. The
// form keeps what was typed in `sessionStorage`, which only this tab sees and which goes with it.
// A job holds no secrets: folders or the name of an image's source, a name, times and how long
// backups stay.

import { KINDS, METHODS, type Hooks, type JobSettings, type Retention, type Schedule } from "./api";
import { field, flag, list, number, oneOf, optional, text, type Check } from "./check";

/** What the job form holds; the excluded patterns as typed, one per line. */
export interface JobDraft extends Omit<JobSettings, "excludes" | "image" | "hooks"> {
  excludes: string;
  /** The source of an image as typed, `null` for a job of files. */
  image: string | null;
  hooks: Hooks;
  /** The name the form suggested from the first folder, `null` once somebody typed one. */
  suggested: string | null;
}

const PREFIX = "hangar-backup-draft-";

/** Where a draft belongs: a new job of a computer, or a job being changed. */
export const draftOfNew = (deviceId: number) => `new-${String(deviceId)}`;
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

/** The same fields in the same order every time, so two drafts compare as text. */
export function draftOf(settings: JobSettings, suggested: string | null): JobDraft {
  return {
    name: settings.name,
    suggested,
    enabled: settings.enabled,
    method: settings.method,
    paths: settings.paths,
    excludes: settings.excludes.join("\n"),
    image: settings.image?.source ?? null,
    schedules: settings.schedules.map(({ kind, weekdays, minute }) => ({ kind, weekdays, minute })),
    retention: { keepLast: settings.retention.keepLast, keepDays: settings.retention.keepDays },
    hooks: { before: settings.hooks?.before ?? null, after: settings.hooks?.after ?? null },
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

const draft: Check<JobDraft> = (value) => ({
  name: field(value, "name", text),
  suggested: field(value, "suggested", optional(text)),
  enabled: field(value, "enabled", flag),
  method: field(value, "method", oneOf(METHODS)),
  paths: field(value, "paths", list(text)),
  excludes: field(value, "excludes", text),
  // A draft from before images had no such field: it was one of files.
  image: field(value, "image", optional(text)),
  schedules: field(value, "schedules", list(schedule)),
  retention: field(value, "retention", retention),
  // A draft from before scripts had no such field either.
  hooks: field(value, "hooks", optional(hooks)) ?? { before: null, after: null },
});

/** `null` when there is none, or none this page can read. */
export function readDraft(place: string): JobDraft | null {
  try {
    const stored = sessionStorage.getItem(PREFIX + place);
    return stored === null ? null : draft(JSON.parse(stored));
  } catch {
    return null;
  }
}

/** Keeps `current`, or nothing when it is just what the form started with. */
export function writeDraft(place: string, current: JobDraft, start: JobDraft) {
  const stored = JSON.stringify(current);
  try {
    if (stored === JSON.stringify(start)) sessionStorage.removeItem(PREFIX + place);
    else sessionStorage.setItem(PREFIX + place, stored);
  } catch {
    // Without a place to keep it, a draft lasts as long as the form.
  }
}

export function forgetDraft(place: string) {
  try {
    sessionStorage.removeItem(PREFIX + place);
  } catch {
    // Nothing was kept then.
  }
}

/** On signing out on purpose: no draft stays behind for whoever uses the tab next. */
export function forgetDrafts() {
  releaseDrafts();
  try {
    for (const name of Object.keys(sessionStorage)) {
      if (name.startsWith(PREFIX)) sessionStorage.removeItem(name);
    }
  } catch {
    // Nothing was kept then.
  }
}
