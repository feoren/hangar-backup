// Getting files back with ease (ADR 0007, crates/hangar-backup-protocol/src/ease.rs): trials of a
// restore, comparing two backups, previews, folders as ZIP, the search through all backups of a
// device and moving to a new one. Names are the server's.

import {
  ask,
  commandStatus,
  entryKind,
  get,
  getPatiently,
  nothing,
  patiently,
  query,
  send,
  ticketed,
  type Answer,
  type SnapshotEntry,
} from "./api";
import { flag, list, number, object, oneOf, optional, text, WrongAnswer } from "./check";
import { reasonOf, type Reason } from "./reason";
import type { Damage } from "./watch";
import * as wire from "./wire";

// Trials

/** How the last trial of a job went: a few files, restored, compared and deleted again. */
export interface TrialResult {
  jobId: number;
  snapshotId: number;
  finishedAt: number;
  /** Restored and the same as in the backup. */
  files: number;
  bytes: number;
  /** Not restored, or not the same. */
  failed: number;
  /** Why it ended before it was through. */
  message: string | null;
  reason?: Reason;
}

export interface TrialStatus {
  /** `null` for only by hand. */
  everyDays: number | null;
  /** The last one of every job that had one. */
  jobs: TrialResult[];
}

const trialResult = object<wire.TrialResult, TrialResult>((value) => ({
  jobId: value("job_id", number),
  snapshotId: value("snapshot_id", number),
  finishedAt: value("finished_at", number),
  files: value("files", number),
  bytes: value("bytes", number),
  failed: value("failed", number),
  message: value("message", optional(text)),
  ...value.all(reasonOf),
}));

const everyDaysOf = object<wire.TrialSettings, number | null>((value) =>
  value("every_days", optional(number)),
);

export const fetchTrials = () =>
  get(
    "/trials",
    object<wire.TrialStatus, TrialStatus>((value) => ({
      everyDays: value("settings", everyDaysOf),
      jobs: value("jobs", list(trialResult)),
    })),
  );

export const saveTrials = (everyDays: number | null) =>
  send("PUT", "/trials", { every_days: everyDays } satisfies wire.TrialSettings, nothing);

export const startTrial = (job: number) =>
  send("POST", `/jobs/${String(job)}/trial`, {}, commandStatus);

/** What a trial says about the backup: that it restores, that it does not, or nothing, because the
 * device could not try it or there was no file to try. */
export type TrialOutcome = "good" | "wrong" | "untried" | "nothing";

export function trialOutcome({ files, failed, message }: TrialResult): TrialOutcome {
  if (failed > 0) return "wrong";
  if (message !== null) return "untried";
  return files > 0 ? "good" : "nothing";
}

/** Whether damage says more than a good trial: it was found since, or in the very backup of which
 * the trial took only a few files. */
export const isOvertaken = (trial: TrialResult, { foundAt, backups }: Damage) =>
  foundAt !== null && (trial.finishedAt < foundAt || backups.has(trial.snapshotId));

/** The jobs whose files did not come back right the last time. */
export const wrongTrials = (trials: TrialStatus | undefined) =>
  (trials?.jobs ?? []).filter((trial) => trialOutcome(trial) === "wrong");

// Comparing two backups

export const CHANGE_KINDS = wire.ChangeKind;
export type ChangeKind = (typeof CHANGE_KINDS)[number];

type Found = Omit<SnapshotEntry, "name">;

/** As it is in the newer backup, a removed one as it was in the older. */
export interface FileChange extends Found {
  what: ChangeKind;
  /** Of a file that changed. */
  sizeBefore: number | null;
}

export interface ChangesPage {
  changes: FileChange[];
  /** The next page; there may be more behind one without any change. */
  next: string | null;
}

const found = object<
  wire.SnapshotEntryKind & Pick<wire.SnapshotEntry, "path" | "modified_ns">,
  Found
>((value) => ({
  path: value("path", text),
  ...value.all(entryKind),
  modifiedMs: value("modified_ns", number) / 1e6,
}));

export const fetchChanges = (snapshot: number, since: number, cursor: string | null) =>
  getPatiently(
    `/snapshots/${String(snapshot)}/changes${query({ since, cursor })}`,
    object<wire.ChangesPage, ChangesPage>((value) => ({
      changes: value(
        "changes",
        list(
          object<wire.Change, FileChange>((change) => ({
            ...change.all(found),
            what: change("what", oneOf(CHANGE_KINDS)),
            sizeBefore: change("size_before", optional(number)),
          })),
        ),
      ),
      next: value("next", optional(text)),
    })),
  );

// Previews

export type Preview =
  /** `address` is good for loading it once. */
  | { kind: "picture" | "pdf"; address: string }
  /** Only ever shown as text, whatever it is. */
  | { kind: "text"; text: string; cut: boolean };

const previewPath = (snapshot: number, path: string) =>
  `/snapshots/${String(snapshot)}/preview${query({ path })}`;

/** Where a picture or a PDF comes from. */
let source = (snapshot: number, path: string) => ticketed(`/api/v1${previewPath(snapshot, path)}`);

/** For a place without a server to load them from, such as the demo. */
export function setPreviewSource(other: typeof source) {
  source = other;
}

/** What kind of preview there is, and the text of one. Pictures and PDF the browser loads itself. */
export async function fetchPreview(snapshot: number, path: string): Promise<Answer<Preview>> {
  const answer = await patiently(() => ask(previewPath(snapshot, path), {}, readPreview));
  if (!answer.ok) return answer;
  const seen = answer.value;
  if (seen.kind === "text") return { ok: true, value: seen };
  const address = await source(snapshot, path);
  return address.ok ? { ok: true, value: { kind: seen.kind, address: address.value } } : address;
}

type Seen = Extract<Preview, { kind: "text" }> | { kind: "picture" | "pdf" };

async function readPreview(response: Response): Promise<Seen> {
  const type = response.headers.get("content-type")?.split(";")[0]?.trim() ?? "";
  if (type === "text/plain") {
    const cut = response.headers.get("hangar-backup-cut") === "1";
    return { kind: "text", text: await response.text(), cut };
  }
  await response.body?.cancel();
  if (type === "application/pdf") return { kind: "pdf" };
  if (type.startsWith("image/") && type !== "image/svg+xml") return { kind: "picture" };
  throw new WrongAnswer("not a preview");
}

/** A folder, or with `null` everything, as a ZIP with the times of this clock. */
export const zipAddress = (snapshot: number, path: string | null) =>
  `/api/v1/snapshots/${String(snapshot)}/zip${query({ path, offset_minutes: -new Date().getTimezoneOffset() })}`;

// The search through all backups of a device

export interface FoundFile extends Found {
  /** The newest backup that holds it. */
  snapshotId: number;
  jobId: number;
  backedUpAt: number;
  /** Whether the newest backup of the job still has it. */
  inNewest: boolean;
}

export interface DeviceSearch {
  found: FoundFile[];
  next: string | null;
  searched: number;
  total: number;
  /** A damaged list was passed over: there may be more. */
  incomplete: boolean;
}

export const searchDevice = (device: number, wanted: string, cursor: string | null) =>
  getPatiently(
    `/devices/${String(device)}/search${query({ q: wanted, cursor })}`,
    object<wire.DeviceSearch, DeviceSearch>((value) => ({
      found: value(
        "found",
        list(
          object<wire.FoundFile, FoundFile>((one) => ({
            ...one.all(found),
            snapshotId: one("snapshot_id", number),
            jobId: one("job_id", number),
            backedUpAt: one("backed_up_at", number),
            inNewest: one("in_newest", flag),
          })),
        ),
      ),
      next: value("next", optional(text)),
      searched: value("searched", number),
      total: value("total", number),
      incomplete: value("incomplete", flag),
    })),
  );

// Moving to a new device

export interface MoveRequest {
  /** 16 to 64 letters, digits or `-`: the same one again gets the same answer, nothing is made twice. */
  requestId: string;
  toDevice: number;
  jobs: number[];
  /** What lies in `from` belongs in `to` there. */
  folder: { from: string; to: string } | null;
  /** Whether the files of the newest backups come along. */
  restore: boolean;
}

export interface MoveAnswer {
  jobs: number[];
  restores: number[];
}

/** A new id for a request. `crypto.randomUUID` is missing on a page without HTTPS, this is not. */
export const newRequestId = () =>
  Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");

export const moveDevice = (
  from: number,
  { requestId, toDevice, jobs, folder, restore }: MoveRequest,
) =>
  send(
    "POST",
    `/devices/${String(from)}/move`,
    {
      request_id: requestId,
      to_device: toDevice,
      jobs,
      folder,
      restore,
    } satisfies wire.MoveRequest,
    object<wire.MoveAnswer, MoveAnswer>((value) => ({
      jobs: value("jobs", list(number)),
      restores: value("restores", list(number)),
    })),
  );
