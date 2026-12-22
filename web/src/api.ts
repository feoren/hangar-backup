// The server's routes and types (docs/http-api.md, crates/hangar-backup-protocol/src/admin.rs).
// Names are the server's. Times are seconds since 1970.

import { noteServerDate } from "./calendar";
import { field, flag, list, number, oneOf, optional, text, type Check, WrongAnswer } from "./check";

/** The error codes this interface has a text for; every other one is `other`. */
export const ERROR_CODES = [
  "wrong_code",
  "wrong_password",
  "too_many_attempts",
  "already_set_up",
  "signed_out",
  "address",
  "not_found",
  "job",
  "method",
  "paths",
  "target",
  "platform",
  "already_running",
  "not_running",
  "restoring",
  "too_many_restores",
  "over",
  "not_listed",
  "silent",
  "damaged",
  "invite",
  "unsupported",
  "copy",
  "query",
  "not_image",
  "image",
  "in_use",
  "content",
  "wrong_list",
] as const;
export type ErrorCode = (typeof ERROR_CODES)[number] | "unreachable" | "other";

export type Answer<T> = { ok: true; value: T } | { ok: false; error: ErrorCode };

export function parseErrorCode(value: unknown): ErrorCode {
  if (typeof value !== "object" || value === null || !("code" in value)) return "other";
  return ERROR_CODES.find((known) => known === value.code) ?? "other";
}

let signedOut: () => void = () => undefined;

/** What happens when an answer says that the session is over. */
export function onSignedOut(then: () => void) {
  signedOut = then;
}

/** Reads a good answer as JSON of the shape `check` expects. */
const json =
  <T>(check: Check<T>) =>
  async (response: Response): Promise<T> => {
    const body: unknown = response.status === 204 ? null : await response.json();
    return check(body);
  };

async function ask<T>(
  path: string,
  init: RequestInit,
  read: (response: Response) => Promise<T>,
): Promise<Answer<T>> {
  let response: Response;
  const sentMs = Date.now();
  try {
    response = await fetch(`/api/v1${path}`, init);
  } catch {
    return { ok: false, error: "unreachable" };
  }
  noteServerDate(response.headers.get("date"), sentMs, Date.now());
  try {
    if (response.ok) return { ok: true, value: await read(response) };
    const error = parseErrorCode(await response.json());
    if (error === "signed_out") signedOut();
    return { ok: false, error };
  } catch (error) {
    if (error instanceof WrongAnswer) console.error(path, error.message);
    return { ok: false, error: "other" };
  }
}

const nothing: Check<null> = () => null;

const get = <T>(path: string, check: Check<T>) => ask(path, {}, json(check));

type Verb = "POST" | "PUT" | "PATCH" | "DELETE";

const changing = (method: Verb, body: object): RequestInit => ({
  method,
  // The server refuses requests without it: another website cannot send it.
  headers: { "content-type": "application/json", "x-hangar-backup": "1" },
  body: JSON.stringify(body),
});

/** A request that changes something. */
const send = <T>(method: Verb, path: string, body: object, check: Check<T>) =>
  ask(path, changing(method, body), json(check));

const query = (values: Record<string, string | number | null>) => {
  const search = new URLSearchParams();
  for (const [name, value] of Object.entries(values)) {
    if (value !== null) search.set(name, String(value));
  }
  const encoded = search.toString();
  return encoded && `?${encoded}`;
};

// Session

const SESSION_STATES = ["setup", "signed_out", "signed_in"] as const;

export interface SessionInfo {
  state: (typeof SESSION_STATES)[number];
  /** Only for whoever is signed in. */
  serverVersion: string | null;
  recoveryKeySaved: boolean;
}

const session: Check<SessionInfo> = (value) => ({
  state: field(value, "state", oneOf(SESSION_STATES)),
  serverVersion: field(value, "server_version", optional(text)),
  recoveryKeySaved: field(value, "recovery_key_saved", flag),
});

export const fetchSession = () => get("/session", session);

export const setUp = (setupCode: string, password: string) =>
  send("POST", "/setup", { setup_code: setupCode, password }, nothing);

export const logIn = (password: string) => send("POST", "/login", { password }, nothing);

export const logOut = () => send("POST", "/logout", {}, nothing);

export const changePassword = (old: string, password: string) =>
  send("POST", "/password", { old, new: password }, nothing);

export const fetchRecoveryKey = (password: string) =>
  send("POST", "/recovery-key", { password }, (value) => field(value, "key", text));

export const setRecoveryKeySaved = () => send("POST", "/recovery-key/saved", {}, nothing);

// Devices

const PLATFORMS = ["windows", "linux", "macos"] as const;
export type Platform = (typeof PLATFORMS)[number];

export interface Device {
  id: number;
  name: string;
  platform: Platform;
  osVersion: string;
  agentVersion: string;
  enrolledAt: number;
  lastSeenAt: number | null;
  online: boolean;
  /** Whether its agent can restore with "keep both"; known after its first contact. */
  canKeepBoth: boolean;
  /** Whether its agent can back up and write back images (feature `image`); known likewise. */
  canImage: boolean;
}

const device: Check<Device> = (value) => ({
  id: field(value, "id", number),
  name: field(value, "name", text),
  platform: field(value, "platform", oneOf(PLATFORMS)),
  osVersion: field(value, "os_version", text),
  agentVersion: field(value, "agent_version", text),
  enrolledAt: field(value, "enrolled_at", number),
  lastSeenAt: field(value, "last_seen_at", optional(number)),
  online: field(value, "online", flag),
  canKeepBoth: field(value, "can_keep_both", optional(flag)) ?? false,
  canImage: field(value, "can_image", optional(flag)) ?? false,
});

export const fetchDevices = () => get("/devices", list(device));

export const renameDevice = (id: number, name: string) =>
  send("PATCH", `/devices/${String(id)}`, { name }, nothing);

export const removeDevice = (id: number) => send("DELETE", `/devices/${String(id)}`, {}, nothing);

export interface Enrollment {
  invite: string;
  expiresAt: number;
}

export const invite = () =>
  send("POST", "/enrollments", {}, (value): Enrollment => ({
    invite: field(value, "invite", text),
    expiresAt: field(value, "expires_at", number),
  }));

// Adding a computer in one step (ADR 0004)

/** A system and a processor the agent is built for, as the server writes it: `windows-x86_64`. */
export interface Target {
  platform: Platform;
  arch: "x86_64" | "aarch64";
}

const ARCHES = ["x86_64", "aarch64"] as const;

const target: Check<Target> = (value) => {
  const [platform, arch, ...rest] = text(value).split("-");
  if (rest.length > 0) throw new WrongAnswer("not a system");
  return { platform: oneOf(PLATFORMS)(platform), arch: oneOf(ARCHES)(arch) };
};

export const targetName = ({ platform, arch }: Target) => `${platform}-${arch}`;

export interface Downloads {
  /** The systems whose agent the server can hand out. */
  targets: Target[];
  /** For `curl --pinnedpubkey`; none behind a proxy with a certificate of its own. */
  pin: string | null;
}

export const fetchDownloads = () =>
  get("/downloads", (value): Downloads => ({
    targets: field(value, "targets", list(target)),
    pin: field(value, "pin", optional(text)),
  }));

/** The Windows agent that installs itself with the invite on a double click. */
export const installer = (system: Target, invite: string) =>
  ask(`/installers/${targetName(system)}`, changing("POST", { invite }), (response) =>
    response.blob(),
  );

export interface BrowseEntry {
  path: string;
  name: string;
  isFolder: boolean;
  size: number | null;
}

export interface Listing {
  entries: BrowseEntry[];
  more: boolean;
}

const listing: Check<Listing> = (value) => ({
  entries: field(
    value,
    "entries",
    list((entry) => ({
      path: field(entry, "path", text),
      name: field(entry, "name", text),
      isFolder: field(entry, "is_folder", flag),
      size: field(entry, "size", optional(number)),
    })),
  ),
  more: field(value, "more", flag),
});

/** Without a path the drives or `/`. */
export const browse = (id: number, path: string | null) =>
  send("POST", `/devices/${String(id)}/browse`, { path }, listing);

// Jobs

export const KINDS = ["full", "incremental", "differential"] as const;
export type Kind = (typeof KINDS)[number];

/** What a job makes between its full backups, for as long as it exists. */
export const METHODS = ["incremental", "differential"] as const;
export type Method = (typeof METHODS)[number];

export interface Schedule {
  kind: Kind;
  /** 0 is Monday. */
  weekdays: number[];
  /** After midnight, by the clock of the device. */
  minute: number;
}

/** A backup stays when one of them keeps it; with neither nothing is deleted. */
export interface Retention {
  keepLast: number | null;
  keepDays: number | null;
}

/** What a job backs up when it is the image of a source (ADR 0005), instead of files. */
export interface ImageSettings {
  /** A file or a device of the device, in its own form: `\\.\PhysicalDrive1`, `/dev/sdb`. */
  source: string;
}

export interface JobSettings {
  name: string;
  /** Whether the schedule counts; by hand a job always starts. */
  enabled: boolean;
  method: Method;
  paths: string[];
  excludes: string[];
  schedules: Schedule[];
  retention: Retention;
  /**
   * Set for a job that backs up an image: `paths` and `excludes` are empty, every backup is a full
   * one, and a snapshot goes back with `restoreImage`. Fixed for as long as the job exists.
   */
  image?: ImageSettings;
}

export interface Job extends JobSettings {
  id: number;
  deviceId: number;
}

export const NEW_JOB: JobSettings = {
  name: "",
  paths: [],
  excludes: [],
  enabled: true,
  method: "incremental",
  // A full one from time to time: only that one sees every change on Windows.
  schedules: [
    { kind: "incremental", weekdays: [0, 1, 2, 3, 4, 5], minute: 12 * 60 },
    { kind: "full", weekdays: [6], minute: 12 * 60 },
  ],
  retention: { keepLast: 10, keepDays: 90 },
};

const schedule: Check<Schedule> = (value) => ({
  kind: field(value, "kind", oneOf(KINDS)),
  weekdays: field(value, "weekdays", list(number)),
  minute: field(value, "minute", number),
});

const retention: Check<Retention> = (value) => ({
  keepLast: field(value, "keep_last", optional(number)),
  keepDays: field(value, "keep_days", optional(number)),
});

const imageSettings: Check<ImageSettings> = (value) => ({
  source: field(value, "source", text),
});

const job: Check<Job> = (value) => ({
  id: field(value, "id", number),
  deviceId: field(value, "device_id", number),
  name: field(value, "name", text),
  paths: field(value, "paths", list(text)),
  excludes: field(value, "excludes", list(text)),
  enabled: field(value, "enabled", flag),
  method: field(value, "method", oneOf(METHODS)),
  schedules: field(value, "schedules", list(schedule)),
  retention: field(value, "retention", retention),
  ...imageOf(value),
});

/** Only a job with an image has the field. */
const imageOf = (value: unknown): { image?: ImageSettings } => {
  const image = field(value, "image", optional(imageSettings));
  return image === null ? {} : { image };
};

const jobBody = ({ retention, ...settings }: JobSettings) => ({
  name: settings.name,
  enabled: settings.enabled,
  method: settings.method,
  paths: settings.paths,
  excludes: settings.excludes,
  schedules: settings.schedules,
  retention: { keep_last: retention.keepLast, keep_days: retention.keepDays },
  ...(settings.image ? { image: { source: settings.image.source } } : {}),
});

export const fetchJobs = () => get("/jobs", list(job));

export const createJob = (deviceId: number, settings: JobSettings) =>
  send("POST", `/devices/${String(deviceId)}/jobs`, jobBody(settings), job);

export const changeJob = (id: number, settings: JobSettings) =>
  send("PUT", `/jobs/${String(id)}`, jobBody(settings), nothing);

export const removeJob = (id: number) => send("DELETE", `/jobs/${String(id)}`, {}, nothing);

// Runs

const RUN_STATES = ["running", "succeeded", "warnings", "failed", "cancelled"] as const;
export type RunState = (typeof RUN_STATES)[number];

export interface RunStats {
  files: number;
  folders: number;
  bytes: number;
  filesRead: number;
  bytesRead: number;
  bytesUploaded: number;
  filesSkipped: number;
}

export interface Run {
  id: number;
  jobId: number;
  jobName: string;
  deviceId: number;
  deviceName: string;
  kind: Kind;
  state: RunState;
  startedAt: number;
  finishedAt: number | null;
  stats: RunStats;
  currentPath: string | null;
  message: string | null;
  restorable: boolean;
  /** The snapshot is an image: it has blocks and no files, and goes back with `restoreImage`. */
  image?: boolean;
}

const stats: Check<RunStats> = (value) => ({
  files: field(value, "files", number),
  folders: field(value, "folders", number),
  bytes: field(value, "bytes", number),
  filesRead: field(value, "files_read", number),
  bytesRead: field(value, "bytes_read", number),
  bytesUploaded: field(value, "bytes_uploaded", number),
  filesSkipped: field(value, "files_skipped", number),
});

const run: Check<Run> = (value) => ({
  id: field(value, "id", number),
  jobId: field(value, "job_id", number),
  jobName: field(value, "job_name", text),
  deviceId: field(value, "device_id", number),
  deviceName: field(value, "device_name", text),
  kind: field(value, "kind", oneOf(KINDS)),
  state: field(value, "state", oneOf(RUN_STATES)),
  startedAt: field(value, "started_at", number),
  finishedAt: field(value, "finished_at", optional(number)),
  stats: field(value, "stats", stats),
  currentPath: field(value, "current_path", optional(text)),
  message: field(value, "message", optional(text)),
  restorable: field(value, "restorable", flag),
  ...(field(value, "image", optional(flag)) ? { image: true } : {}),
});

export interface Warning {
  path: string;
  message: string;
}

const warning: Check<Warning> = (value) => ({
  path: field(value, "path", text),
  message: field(value, "message", text),
});

export interface RunDetails extends Run {
  warnings: Warning[];
}

export const RUNS_PER_PAGE = 50;

export const fetchRuns = (filter: { job: number | null; before: number | null }) =>
  get(
    `/runs${query({ job_id: filter.job, before: filter.before, limit: RUNS_PER_PAGE })}`,
    list(run),
  );

export const fetchRun = (id: number) =>
  get(`/runs/${String(id)}`, (value): RunDetails => ({
    ...run(value),
    warnings: field(value, "warnings", list(warning)),
  }));

export const cancelRun = (id: number) => send("POST", `/runs/${String(id)}/cancel`, {}, nothing);

export interface PastRun {
  id: number;
  jobId: number;
  kind: Kind;
  state: RunState;
  startedAt: number;
  restorable: boolean;
}

/** A backup that is ordered and has not begun. */
export interface WaitingRun {
  commandId: number;
  jobId: number;
  /** The device has the order and is busy with something else. */
  taken: boolean;
}

export interface Overview {
  snapshots: number;
  sourceBytes: number;
  storedBytes: number | null;
  freeBytes: number | null;
  /** Set while the server cannot free space; names the damaged backup when deleting it helps. */
  sweepBlocked: { snapshotId: number | null } | null;
  /** The database was older than the backups: no job deletes any until somebody has looked. */
  retentionHeld: boolean;
  waiting: WaitingRun[];
  running: Run[];
  latest: Run[];
  history: PastRun[];
}

const overview: Check<Overview> = (value) => ({
  snapshots: field(value, "snapshots", number),
  sourceBytes: field(value, "source_bytes", number),
  storedBytes: field(value, "stored_bytes", optional(number)),
  freeBytes: field(value, "free_bytes", optional(number)),
  sweepBlocked: field(
    value,
    "sweep_blocked",
    optional((blocked) => ({ snapshotId: field(blocked, "snapshot_id", optional(number)) })),
  ),
  waiting: field(
    value,
    "waiting",
    list((waiting) => ({
      commandId: field(waiting, "command_id", number),
      jobId: field(waiting, "job_id", number),
      taken: field(waiting, "taken", flag),
    })),
  ),
  retentionHeld: field(value, "retention_held", flag),
  running: field(value, "running", list(run)),
  latest: field(value, "latest", list(run)),
  history: field(
    value,
    "history",
    list((past) => ({
      id: field(past, "id", number),
      jobId: field(past, "job_id", number),
      kind: field(past, "kind", oneOf(KINDS)),
      state: field(past, "state", oneOf(RUN_STATES)),
      startedAt: field(past, "started_at", number),
      restorable: field(past, "restorable", flag),
    })),
  ),
});

export const fetchOverview = () => get("/overview", overview);

export const resumeRetention = () => send("POST", "/retention/resume", {}, nothing);

/** What the runs of one day on one device did. Days without any are missing. */
export interface DayFigures {
  /** Days since 1970 on the clock of the question; a calendar day of this one in `calendar.ts`. */
  day: number;
  deviceId: number;
  succeeded: number;
  warnings: number;
  failed: number;
  bytesUploaded: number;
}

const dayFigures: Check<DayFigures> = (value) => ({
  day: field(value, "day", number),
  deviceId: field(value, "device_id", number),
  succeeded: field(value, "succeeded", number),
  warnings: field(value, "warnings", number),
  failed: field(value, "failed", number),
  bytesUploaded: field(value, "bytes_uploaded", number),
});

export const fetchStatistics = (days: number, offsetMinutes: number) =>
  get(`/statistics${query({ days, offset_minutes: offsetMinutes })}`, list(dayFigures));

// Commands

/** One of the last restores, for finding it again. */
export interface Restore {
  id: number;
  /** The backup it restores from. */
  snapshotId: number;
  jobName: string;
  snapshotAt: number;
  deviceName: string;
  orderedAt: number;
  state: RunState;
  /** Files that were there already and stayed as they were. */
  kept: number;
  /** How far it is while it runs; `null` while it waits, when it is over, or without a word. */
  progress: RestoreProgress | null;
}

/**
 * What a running restore has done. Done are `files + kept + failed` of `totalFiles`; `bytes` is what
 * was written, so it is for showing, not for a bar: the total includes what stays.
 */
export interface RestoreProgress {
  files: number;
  bytes: number;
  kept: number;
  failed: number;
  /** `null` until the server has counted what the order takes. */
  totalFiles: number | null;
  totalBytes: number | null;
}

const restoreProgress: Check<RestoreProgress> = (value) => ({
  files: field(value, "files", number),
  bytes: field(value, "bytes", number),
  kept: field(value, "kept", number),
  failed: field(value, "failed", number),
  totalFiles: field(value, "total_files", optional(number)),
  totalBytes: field(value, "total_bytes", optional(number)),
});

const restoreEntry: Check<Restore> = (value) => ({
  id: field(value, "id", number),
  snapshotId: field(value, "snapshot_id", number),
  jobName: field(value, "job_name", text),
  snapshotAt: field(value, "snapshot_at", number),
  deviceName: field(value, "device_name", text),
  orderedAt: field(value, "ordered_at", number),
  state: field(value, "state", oneOf(RUN_STATES)),
  kept: field(value, "kept", number),
  progress: field(value, "progress", optional(restoreProgress)),
});

export const fetchRestores = () => get("/restores", list(restoreEntry));

/** One restore by the id of its command, for following it while it runs. */
export const fetchRestore = (id: number) => get(`/restores/${String(id)}`, restoreEntry);

export type CommandResult =
  | { result: "done" }
  | {
      result: "restored";
      files: number;
      bytes: number;
      kept: number;
      failed: number;
      warnings: Warning[];
    }
  | { result: "failed"; message: string; warnings: Warning[] }
  /** The admin withdrew it. */
  | { result: "cancelled" };

export interface CommandStatus {
  id: number;
  /** `null` while the device has not answered. */
  result: CommandResult | null;
}

const commandResult: Check<CommandResult> = (value) => {
  const result = field(
    value,
    "result",
    oneOf(["done", "restored", "failed", "cancelled"] as const),
  );
  switch (result) {
    case "done":
    case "cancelled":
      return { result };
    case "restored":
      return {
        result,
        files: field(value, "files", number),
        bytes: field(value, "bytes", number),
        kept: field(value, "kept", number),
        failed: field(value, "failed", number),
        warnings: field(value, "warnings", list(warning)),
      };
    case "failed":
      return {
        result,
        message: field(value, "message", text),
        warnings: field(value, "warnings", optional(list(warning))) ?? [],
      };
  }
};

const commandStatus: Check<CommandStatus> = (value) => ({
  id: field(value, "id", number),
  result: field(value, "result", optional(commandResult)),
});

export const runJob = (id: number, kind: Kind) =>
  send("POST", `/jobs/${String(id)}/run`, { kind }, commandStatus);

export const fetchCommand = (id: number) => get(`/commands/${String(id)}`, commandStatus);

export const cancelCommand = (id: number) =>
  send("POST", `/commands/${String(id)}/cancel`, {}, nothing);

// Snapshots

const ENTRY_TYPES = ["file", "directory", "symlink"] as const;

export interface SnapshotEntry {
  path: string;
  name: string;
  type: (typeof ENTRY_TYPES)[number];
  size: number | null;
  /** Milliseconds, as `Date` wants them. */
  modifiedMs: number;
}

export interface SnapshotFolder {
  entries: SnapshotEntry[];
  next: string | null;
}

const snapshotFolder: Check<SnapshotFolder> = (value) => ({
  entries: field(
    value,
    "entries",
    list((entry) => ({
      path: field(entry, "path", text),
      name: field(entry, "name", text),
      type: field(entry, "type", oneOf(ENTRY_TYPES)),
      size: field(entry, "size", optional(number)),
      modifiedMs: field(entry, "modified_ns", number) / 1e6,
    })),
  ),
  next: field(value, "next", optional(text)),
});

export const fetchFolder = (snapshot: number, path: string | null, after: string | null) =>
  get(`/snapshots/${String(snapshot)}/entries${query({ path, after })}`, snapshotFolder);

/** Entries of a search through a backup have the shape of a folder's; `next` goes on the search. */
export interface SnapshotSearchOptions {
  /** Only below this folder. */
  path?: string | null;
  /** The `next` of the answer before. */
  after?: string | null;
  /** At most 500; 100 when missing. */
  limit?: number;
}

/**
 * Looks for names that hold `text` (not case sensitive) through a whole backup, in the order of
 * its file list. An answer reads a limited part of the list: when `next` is set, ask again with it
 * as `after`, even if `entries` is empty. Error `query` for an empty or too long text.
 */
export const searchSnapshot = (
  snapshot: number,
  text: string,
  options: SnapshotSearchOptions = {},
) =>
  get(
    `/snapshots/${String(snapshot)}/search${query({
      q: text,
      path: options.path ?? null,
      after: options.after ?? null,
      limit: options.limit ?? null,
    })}`,
    snapshotFolder,
  );

export const fileAddress = (snapshot: number, path: string) =>
  `/api/v1/snapshots/${String(snapshot)}/file${query({ path })}`;

export const removeSnapshot = (id: number) =>
  send("DELETE", `/snapshots/${String(id)}`, {}, nothing);

export interface RestoreRequest {
  deviceId: number;
  /** Empty means everything. */
  paths: string[];
  /** `null` is the original place. */
  folder: string | null;
  overwrite: boolean;
  /**
   * Keep what is there and put the file from the backup beside it, as `Report (restored
   * 2026-12-17).docx`. Wins over `overwrite`. Only for a device whose `canKeepBoth` is set: the
   * server answers 409 `unsupported` otherwise.
   */
  keepBoth?: boolean;
  /** The word in the name of the copy, in the language of the interface; "restored" if missing. */
  copyLabel?: string;
}

export const restore = (snapshot: number, request: RestoreRequest) =>
  send(
    "POST",
    `/snapshots/${String(snapshot)}/restore`,
    {
      device_id: request.deviceId,
      paths: request.paths,
      target:
        request.folder === null ? { type: "original" } : { type: "folder", path: request.folder },
      existing: request.keepBoth ? "keep_both" : request.overwrite ? "overwrite" : "keep",
      ...(request.keepBoth
        ? {
            copy_label: request.copyLabel ?? null,
            // The day in the name is the one of this computer's clock.
            offset_minutes: -new Date().getTimezoneOffset(),
          }
        : {}),
    },
    commandStatus,
  );

export interface ImageRestoreRequest {
  /** The device that writes the image, which needs an agent that can; the one it came from if null. */
  deviceId: number | null;
  /** An absolute file name of that device, in its own form; devices are refused for now. The admin chose it; nothing else is written. */
  target: string;
  /** Whether a file that is there already may be replaced. */
  overwrite: boolean;
}

/**
 * Writes the image of a snapshot back, byte for byte, and checks every block. 409 `not_image` for a
 * snapshot of files, `unsupported` for an agent that cannot, `in_use` for a source that is being
 * read right now. The agent says how it went with the command's result.
 */
export const restoreImage = (snapshot: number, request: ImageRestoreRequest) =>
  send(
    "POST",
    `/snapshots/${String(snapshot)}/restore-image`,
    { device_id: request.deviceId, target: request.target, overwrite: request.overwrite },
    commandStatus,
  );
