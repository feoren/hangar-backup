// The server's routes and types (docs/http-api.md, crates/hangar-backup-protocol/src/admin.rs).
// Names are the server's. Times are seconds since 1970.

import { noteServerDate } from "./calendar";
import { reasonOf, type Reason } from "./reason";
import { field, flag, list, number, oneOf, optional, text, type Check, WrongAnswer } from "./check";
import { forgetSecret, keepSecret, withSecret } from "./secret";

/** The error codes this interface has a text for; every other one is `other`. */
export const ERROR_CODES = [
  "wrong_code",
  "wrong_password",
  "too_many_attempts",
  "code_paused",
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
  "restoring_files",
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
  "code_needed",
  "code",
  "notices",
  "running",
  "copy_target",
  "foreign",
  "kept",
  "limits",
  "already_on",
  "not_begun",
  "label",
  "too_many",
  "no_backup",
  "trials",
  "snapshots",
  "no_preview",
  "too_large",
  "move",
  "check",
  "busy",
  "copy_place",
  "name",
  "password_length",
  "password_common",
  "disk_full",
  "timeout",
  "internal",
  "not_set_up",
  "never",
  "path",
  "paused",
  "pause",
  "quota",
  "no_update",
  "admin_only",
  "locked",
  "member",
  "lock",
  "detached",
  "notices_waiting",
  "http_version",
  "image_limit",
  "image_compressed",
  "image_encrypted",
  "image_link",
  "image_damaged",
  "image_unsupported",
] as const;
export type ErrorCode = (typeof ERROR_CODES)[number] | "unreachable" | "other";

export type Answer<T> =
  | { ok: true; value: T }
  /** `retryAfter` in seconds, when the server says when to ask again; `until` since 1970, when it
   * says from when on it would do it. */
  | { ok: false; error: ErrorCode; retryAfter?: number; until?: number };

/** Whether an answer may still come: the question got lost on the way, not the order. */
export const isLostOnTheWay = (error: ErrorCode) => error === "unreachable" || error === "timeout";

export function parseErrorCode(value: unknown): ErrorCode {
  if (typeof value !== "object" || value === null || !("code" in value)) return "other";
  return ERROR_CODES.find((known) => known === value.code) ?? "other";
}

function untilOf(body: unknown): { until?: number } {
  if (typeof body !== "object" || body === null || !("until" in body)) return {};
  return typeof body.until === "number" ? { until: body.until } : {};
}

const API = "/api/v1";

let signedOut: () => void = () => undefined;

/** What happens when an answer says that the session is over. */
export function onSignedOut(then: () => void) {
  signedOut = then;
}

/** The answer to a HEAD has no body: the server says the code of an error here as well. */
const CODE_HEADER = "x-error-code";

/** Reads a good answer as JSON of the shape `check` expects. */
const json =
  <T>(check: Check<T>) =>
  async (response: Response): Promise<T> => {
    const body: unknown = response.status === 204 ? null : await response.json();
    return check(body);
  };

/** Sends a request and reads a good answer with `read`. */
export async function ask<T>(
  path: string,
  init: RequestInit,
  read: (response: Response) => Promise<T>,
): Promise<Answer<T>> {
  let response: Response;
  const sentMs = Date.now();
  try {
    response = await fetch(`${API}${path}`, { ...init, headers: withSecret(init.headers) });
  } catch {
    return { ok: false, error: "unreachable" };
  }
  noteServerDate(response.headers.get("date"), sentMs, Date.now());
  try {
    if (response.ok) return { ok: true, value: await read(response) };
    const body: unknown =
      init.method === "HEAD" ? { code: response.headers.get(CODE_HEADER) } : await response.json();
    const error = parseErrorCode(body);
    if (error === "signed_out") signedOut();
    const seconds = Number(response.headers.get("retry-after") ?? "");
    return { ok: false, error, ...(seconds > 0 && { retryAfter: seconds }), ...untilOf(body) };
  } catch (error) {
    if (error instanceof WrongAnswer) console.error(path, error.message);
    return { ok: false, error: "other" };
  }
}

export const nothing: Check<null> = () => null;

export const get = <T>(path: string, check: Check<T>) => ask(path, {}, json(check));

/** Longer than this nobody is kept waiting without a word. */
const SHORT_WAIT_SECONDS = 10;
const PATIENCE_MS = 30_000;
const MORE_TRIES = 2;

/** Asks a busy server again by itself after the short while it names. When there is still no room
 * then, or it names a longer one, the refusal is the answer. */
export async function patiently<T>(
  question: () => Promise<Answer<T>>,
  signal?: AbortSignal,
): Promise<Answer<T>> {
  const begun = Date.now();
  for (let tries = 0; ; tries += 1) {
    const answer = await question();
    if (answer.ok || answer.error !== "busy" || answer.retryAfter === undefined) return answer;
    const seconds = answer.retryAfter;
    const enough = tries === MORE_TRIES || Date.now() - begun > PATIENCE_MS;
    if (enough || seconds > SHORT_WAIT_SECONDS) return answer;
    await new Promise((resolve) => setTimeout(resolve, seconds * 1000));
    if (signal?.aborted) return answer;
  }
}

/** For what the server makes only a few of at a time. */
export const getPatiently = <T>(path: string, check: Check<T>) => patiently(() => get(path, check));

/** Whether the server would send this download (`fileAddress` and its like). Takes nothing.
 * `signal` ends the question, and with it what the server reads for it. */
export const tryDownload = (address: string, signal?: AbortSignal) =>
  patiently(
    () =>
      ask(address.replace(API, ""), { method: "HEAD", ...(signal && { signal }) }, () =>
        Promise.resolve(null),
      ),
    signal,
  );

type Verb = "POST" | "PUT" | "PATCH" | "DELETE";

const changing = (method: Verb, body: object): RequestInit => ({
  method,
  // The server refuses requests without it: another website cannot send it.
  headers: { "content-type": "application/json", "x-hangar-backup": "1" },
  body: JSON.stringify(body),
});

/** A request that changes something. */
export const send = <T>(method: Verb, path: string, body: object, check: Check<T>) =>
  ask(path, changing(method, body), json(check));

/** `address` as the browser may load it by itself, which it does without the secret of this page:
 * once, and within a minute. */
export async function ticketed(address: string, signal?: AbortSignal): Promise<Answer<string>> {
  const order = changing("POST", { address: address.replace(API, "") });
  const answer = await ask(
    "/tickets",
    { ...order, ...(signal && { signal }) },
    json((value) => field(value, "ticket", text)),
  );
  if (!answer.ok) return answer;
  // The last parameter: the server takes everything before it for the address.
  const sign = address.includes("?") ? "&" : "?";
  return { ok: true, value: `${address}${sign}ticket=${answer.value}` };
}

export const query = (values: Record<string, string | number | null>) => {
  const search = new URLSearchParams();
  for (const [name, value] of Object.entries(values)) {
    if (value !== null) search.set(name, String(value));
  }
  const encoded = search.toString();
  return encoded && `?${encoded}`;
};

// Session

const SESSION_STATES = ["setup", "signed_out", "signed_in"] as const;
const ROLES = ["admin", "member"] as const;

export interface SessionInfo {
  state: (typeof SESSION_STATES)[number];
  /** Only for whoever is signed in. */
  serverVersion: string | null;
  recoveryKeySaved: boolean;
  /** The admin where the server names nobody: an older one knows no members. */
  role: (typeof ROLES)[number];
  /** Of the member who is signed in. */
  name: string | null;
  /** Whether signing in needs a name. */
  hasMembers: boolean;
}

const session: Check<SessionInfo> = (value) => ({
  state: field(value, "state", oneOf(SESSION_STATES)),
  serverVersion: field(value, "server_version", optional(text)),
  recoveryKeySaved: field(value, "recovery_key_saved", flag),
  role: field(value, "role", optional(oneOf(ROLES))) ?? "admin",
  name: field(value, "name", optional(text)),
  hasMembers: field(value, "has_members", optional(flag)) ?? false,
});

export const fetchSession = () => get("/session", session);

/** Everything that signs in: from then on this tab has the secret of the session. */
export async function signIn(path: string, body: object): Promise<Answer<null>> {
  const answer = await send("POST", path, body, (value) => field(value, "secret", text));
  if (!answer.ok) return answer;
  keepSecret(answer.value);
  return { ok: true, value: null };
}

export const setUp = (setupCode: string, password: string) =>
  signIn("/setup", { setup_code: setupCode, password });

/** The one of the second factor or a recovery code; the server asks for it when needed. */
export const withCode = (code: string | undefined) =>
  code === undefined ? {} : { code: code.replace(/\s/g, "") };

/** What somebody shows again before protection is taken away or somebody gets access. */
export interface Identity {
  password: string;
  code: string | undefined;
}

export const withIdentity = (identity: Identity | undefined) =>
  identity ? { password: identity.password, ...withCode(identity.code) } : {};

/** Without a name it is the admin. */
export const logIn = (name: string, password: string, code?: string) =>
  signIn("/login", {
    ...(name.trim() !== "" && { name: name.trim() }),
    password,
    ...withCode(code),
  });

export async function logOut() {
  const answer = await send("POST", "/logout", {}, nothing);
  if (answer.ok) forgetSecret();
  return answer;
}

export const changePassword = (old: string, password: string, code?: string) =>
  send("POST", "/password", { old, new: password, ...withCode(code) }, nothing);

export const fetchRecoveryKey = (password: string, code?: string) =>
  send("POST", "/recovery-key", { password, ...withCode(code) }, (value) =>
    field(value, "key", text),
  );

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
  /** Whether its agent backs up and writes back whole disks (feature `disks`); known likewise. */
  canDisks: boolean;
  /** Whether its agent keeps to limits, and whether it can run hooks; both known likewise. */
  canLimit: boolean;
  canHooks: boolean;
  /** Whether its agent can try out a restore; known likewise. */
  canTry: boolean;
  /** Whether its agent can say which folders and drives there are; known likewise. */
  canFolders: boolean;
  /** Whether its agent notices a drive that is connected; known likewise. */
  canDrives: boolean;
  /** Whether its agent keeps to a pause, and whether it can wake its computer; known likewise. */
  canPause: boolean;
  canWake: boolean;
  /** Whether its agent never writes through links, without which a member cannot restore there. */
  canNoLinks: boolean;
  /** It may not connect any more; its backups are still there. */
  detached: boolean;
  limits: DeviceLimits;
  /** It makes no backups for now. Not the same as a job that is off. */
  pause: Pause | null;
  /** Whether it wakes from sleep for its schedule. */
  wake: boolean;
  quota: Quota | null;
  /** A newer agent the server has for it. */
  update: AgentUpdate | null;
}

export interface Pause {
  sinceMs: number;
  /** By the server's clock; `null` until somebody goes on. */
  untilMs: number | null;
  /** `device`: somebody at the computer itself, with the icon. */
  by: "admin" | "device";
}

/** What the backups of a device may take. Above it no new one begins; nothing is deleted for it. */
export interface Quota {
  bytes: number | null;
  /** What two devices share counts for both. */
  usedBytes: number;
  /** `null` before it was measured for the first time. */
  measuredMs: number | null;
}

export interface AgentUpdate {
  version: string;
  /** While an order for it is open, or since the last one failed. */
  order: UpdateOrder | null;
}

export type UpdateOrder = { state: "waiting" } | { state: "failed"; atMs: number; reason?: Reason };

/** What a scheduled backup of a device waits for, and how fast it sends. */
export interface DeviceLimits {
  uploadKibPerSecond: number | null;
  waitOnBattery: boolean;
  waitOnMetered: boolean;
}

export const NO_LIMITS: DeviceLimits = {
  uploadKibPerSecond: null,
  waitOnBattery: false,
  waitOnMetered: false,
};

const deviceLimits: Check<DeviceLimits> = (value) => ({
  uploadKibPerSecond: field(value, "upload_kib_per_second", optional(number)),
  waitOnBattery: field(value, "wait_on_battery", optional(flag)) ?? false,
  waitOnMetered: field(value, "wait_on_metered", optional(flag)) ?? false,
});

const pause: Check<Pause> = (value) => ({
  sinceMs: field(value, "since_ms", number),
  untilMs: field(value, "until_ms", optional(number)),
  by: field(value, "by", oneOf(["admin", "device"] as const)),
});

const quota: Check<Quota> = (value) => ({
  bytes: field(value, "bytes", optional(number)),
  usedBytes: field(value, "used_bytes", number),
  measuredMs: field(value, "measured_ms", optional(number)),
});

const updateOrder: Check<UpdateOrder> = (value) => {
  const state = field(value, "state", oneOf(["waiting", "failed"] as const));
  return state === "waiting"
    ? { state }
    : { state, atMs: field(value, "at_ms", number), ...reasonOf(value) };
};

const agentUpdate: Check<AgentUpdate> = (value) => ({
  version: field(value, "version", text),
  order: field(value, "order", optional(updateOrder)),
});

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
  canDisks: field(value, "can_disks", optional(flag)) ?? false,
  canLimit: field(value, "can_limit", optional(flag)) ?? false,
  canHooks: field(value, "can_hooks", optional(flag)) ?? false,
  canTry: field(value, "can_try", optional(flag)) ?? false,
  canFolders: field(value, "can_folders", optional(flag)) ?? false,
  canDrives: field(value, "can_drives", optional(flag)) ?? false,
  canPause: field(value, "can_pause", optional(flag)) ?? false,
  canWake: field(value, "can_wake", optional(flag)) ?? false,
  canNoLinks: field(value, "can_no_links", optional(flag)) ?? false,
  detached: field(value, "detached", optional(flag)) ?? false,
  limits: field(value, "limits", optional(deviceLimits)) ?? NO_LIMITS,
  pause: field(value, "pause", optional(pause)),
  wake: field(value, "wake", optional(flag)) ?? false,
  quota: field(value, "quota", optional(quota)),
  update: field(value, "update", optional(agentUpdate)),
});

export const fetchDevices = () => get("/devices", list(device));

export const renameDevice = (id: number, name: string) =>
  send("PATCH", `/devices/${String(id)}`, { name }, nothing);

export const removeDevice = (id: number) => send("DELETE", `/devices/${String(id)}`, {}, nothing);

/** Ends its access and turns its jobs off. Its backups stay. */
export const detachDevice = (id: number) =>
  send("DELETE", `/devices/${String(id)}/access`, {}, nothing);

export const setLimits = (id: number, limits: DeviceLimits) =>
  send(
    "PUT",
    `/devices/${String(id)}/limits`,
    {
      upload_kib_per_second: limits.uploadKibPerSecond,
      wait_on_battery: limits.waitOnBattery,
      wait_on_metered: limits.waitOnMetered,
    },
    nothing,
  );

/** `null` until somebody goes on. The server counts the minutes by its own clock. */
export const pauseDevice = (id: number, minutes: number | null) =>
  send("PUT", `/devices/${String(id)}/pause`, { minutes }, nothing);

export const resumeDevice = (id: number) =>
  send("DELETE", `/devices/${String(id)}/pause`, {}, nothing);

export const setWake = (id: number, wake: boolean) =>
  send("PUT", `/devices/${String(id)}/wake`, { wake }, nothing);

/** `null` for no limit. */
export const setQuota = (id: number, bytes: number | null) =>
  send("PUT", `/devices/${String(id)}/quota`, { bytes }, nothing);

/** Orders the newer agent for a device; `Device.update` says how it goes. */
export const updateAgent = (id: number) =>
  send("POST", `/devices/${String(id)}/update`, {}, nothing);

/** The scripts a device may run around a backup; they lie in a folder of its agent. */
export interface HookScripts {
  names: string[];
  folder: string;
}

export const fetchHooks = (id: number) =>
  send("POST", `/devices/${String(id)}/hooks`, {}, (value): HookScripts => ({
    names: field(value, "names", list(text)),
    folder: field(value, "folder", text),
  }));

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

/** What a disk is recognized by, also after its path changed with a restart. */
export interface DiskId {
  serial: string;
  bytes: number;
}

/** What a job backs up when it is the image of a source (ADR 0005), instead of files. */
export interface ImageSettings {
  /** A file or a device of the device, in its own form: `\\.\PhysicalDrive1`, `/dev/sdb`. */
  source: string;
  /** Set for a whole disk: `source` is then only where the disk was seen last. */
  disk?: DiskId;
}

/** Scripts of the device that run before and after each backup of a job. */
export interface Hooks {
  before: string | null;
  after: string | null;
}

/** Backs up when a drive is connected, beside the schedules. */
export interface OnConnect {
  /** What the drive keeps when its letter changes. */
  volume: string;
  /** Not again within so many hours of the last good backup. */
  everyHours: number;
}

/** The most the server takes: 30 days. */
export const MOST_HOURS = 720;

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
  /** Missing when no script runs. */
  hooks?: Hooks;
  /** Missing when no drive starts it; never for an image. */
  onConnect?: OnConnect;
}

const HELD = ["restoring", "restore_failed"] as const;

export interface Job extends JobSettings {
  id: number;
  deviceId: number;
  /** Off since a move: until its files are there, or because not all of them came. */
  held?: (typeof HELD)[number];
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

export const diskId: Check<DiskId> = (value) => ({
  serial: field(value, "serial", text),
  bytes: field(value, "bytes", number),
});

const imageSettings: Check<ImageSettings> = (value) => {
  const disk = field(value, "disk", optional(diskId));
  return { source: field(value, "source", text), ...(disk && { disk }) };
};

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
  ...hooksOf(value),
  ...onConnectOf(value),
  ...heldOf(value),
});

/** Only a job with an image has the field. */
const imageOf = (value: unknown): { image?: ImageSettings } => {
  const image = field(value, "image", optional(imageSettings));
  return image === null ? {} : { image };
};

const heldOf = (value: unknown): Pick<Job, "held"> => {
  const held = field(value, "held", optional(oneOf(HELD)));
  return held === null ? {} : { held };
};

const hooks: Check<Hooks> = (value) => ({
  before: field(value, "before", optional(text)),
  after: field(value, "after", optional(text)),
});

/** A job without a script has no field, whichever way the server says it. */
const hooksOf = (value: unknown): { hooks?: Hooks } => {
  const set = field(value, "hooks", optional(hooks));
  return set === null || (set.before === null && set.after === null) ? {} : { hooks: set };
};

const onConnectOf = (value: unknown): { onConnect?: OnConnect } => {
  const onConnect = field(
    value,
    "on_connect",
    optional((set) => ({
      volume: field(set, "volume", text),
      everyHours: field(set, "every_hours", number),
    })),
  );
  return onConnect === null ? {} : { onConnect };
};

const diskBody = ({ serial, bytes }: DiskId) => ({ serial, bytes });

const jobBody = ({ retention, ...settings }: JobSettings) => ({
  name: settings.name,
  enabled: settings.enabled,
  method: settings.method,
  paths: settings.paths,
  excludes: settings.excludes,
  schedules: settings.schedules,
  retention: { keep_last: retention.keepLast, keep_days: retention.keepDays },
  ...(settings.image
    ? {
        image: {
          source: settings.image.source,
          ...(settings.image.disk && { disk: diskBody(settings.image.disk) }),
        },
      }
    : {}),
  ...(settings.hooks ? { hooks: settings.hooks } : {}),
  ...(settings.onConnect
    ? {
        on_connect: {
          volume: settings.onConnect.volume,
          every_hours: settings.onConnect.everyHours,
        },
      }
    : {}),
});

export const fetchJobs = () => get("/jobs", list(job));

export const createJob = (deviceId: number, settings: JobSettings) =>
  send("POST", `/devices/${String(deviceId)}/jobs`, jobBody(settings), job);

/** The password is asked for only when the job keeps fewer backups than before. */
export const changeJob = (id: number, settings: JobSettings, identity?: Identity) =>
  send("PUT", `/jobs/${String(id)}`, { ...jobBody(settings), ...withIdentity(identity) }, nothing);

/**
 * Changes a job as it is now, not as it was when the page was opened: somebody may have paused or
 * changed it since. `null` from `change` leaves it as it is.
 */
export async function changeLatest(
  id: number,
  change: (job: Job) => JobSettings | null,
  identity?: Identity,
): Promise<Answer<null>> {
  const jobs = await fetchJobs();
  if (!jobs.ok) return jobs;
  const job = jobs.value.find((known) => known.id === id);
  if (!job) return { ok: false, error: "not_found" };
  const next = change(job);
  return next === null ? { ok: true, value: null } : changeJob(id, next, identity);
}

export const removeJob = (id: number) => send("DELETE", `/jobs/${String(id)}`, {}, nothing);

// Runs

const RUN_STATES = ["running", "succeeded", "warnings", "failed", "cancelled"] as const;
export type RunState = (typeof RUN_STATES)[number];

/** What started a run: `local` somebody at the device itself, `connected` a drive that came. */
const TRIGGERS = ["schedule", "manual", "local", "connected"] as const;
export type Trigger = (typeof TRIGGERS)[number];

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
  trigger: Trigger;
  state: RunState;
  startedAt: number;
  finishedAt: number | null;
  stats: RunStats;
  currentPath: string | null;
  message: string | null;
  restorable: boolean;
  /** The snapshot is an image: it has blocks and no files, and goes back with `restoreImage`. */
  image?: boolean;
  /** The last check of the store found it damaged. */
  damaged?: true;
  /** It runs, and waits for the end of a pause. */
  held?: true;
  /** It ended for a pause, and is made again after it. */
  postponed?: true;
  /** The name it is kept under: no rule and nobody deletes it until that ends. */
  kept?: string;
  /** Nobody can delete it before, because of the lock period. */
  lockedUntil?: number;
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
  trigger: field(value, "trigger", oneOf(TRIGGERS)),
  state: field(value, "state", oneOf(RUN_STATES)),
  startedAt: field(value, "started_at", number),
  finishedAt: field(value, "finished_at", optional(number)),
  stats: field(value, "stats", stats),
  currentPath: field(value, "current_path", optional(text)),
  message: field(value, "message", optional(text)),
  restorable: field(value, "restorable", flag),
  ...(field(value, "image", optional(flag)) ? { image: true } : {}),
  ...(field(value, "held", optional(flag)) ? { held: true } : {}),
  ...postponedOf(value),
  ...damagedOf(value),
  ...keptOf(value),
  ...lockedOf(value),
});

const postponedOf = (value: unknown): { postponed?: true } =>
  field(value, "postponed", optional(flag)) ? { postponed: true } : {};

const damagedOf = (value: unknown): { damaged?: true } =>
  field(value, "damaged", optional(flag)) ? { damaged: true } : {};

const keptOf = (value: unknown): { kept?: string } => {
  const kept = field(value, "kept", optional(text));
  return kept === null ? {} : { kept };
};

const lockedOf = (value: unknown): { lockedUntil?: number } => {
  const lockedUntil = field(value, "locked_until", optional(number));
  return lockedUntil === null ? {} : { lockedUntil };
};

export interface Warning {
  path: string;
  /** In English, for a reason nobody named or this interface does not know. */
  message: string;
  reason?: Reason;
}

const warning: Check<Warning> = (value) => ({
  path: field(value, "path", text),
  message: field(value, "message", text),
  ...reasonOf(value),
});

export interface RunDetails extends Run {
  /** Why it ended as it did, beside `message`. */
  reason?: Reason;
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
    ...reasonOf(value),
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
  /** 0 with the state `warnings`: every file is there, and only the script after it failed. */
  filesSkipped: number;
  /** As in `Run`. */
  damaged?: true;
  postponed?: true;
}

/** A backup that is ordered and has not begun. */
export interface WaitingRun {
  commandId: number;
  jobId: number;
  /** The device has the order and is busy with something else. */
  taken: boolean;
}

/** A backup in which far more changed than usual, as after an attack or a big mistake. */
export interface Alarm {
  /** The id of the backup. */
  id: number;
  jobId: number;
  at: number;
  changed: number;
  removed: number;
  /** Files in the backup it was compared with. */
  total: number;
  /** The backup it was compared with, as long as it is there: the one before, or an older one. */
  before: number | null;
}

const alarm: Check<Alarm> = (value) => ({
  id: field(value, "id", number),
  jobId: field(value, "job_id", number),
  at: field(value, "at", number),
  changed: field(value, "changed", number),
  removed: field(value, "removed", number),
  total: field(value, "total", number),
  before: field(value, "before", optional(number)),
});

/** Says that all is well: the job deletes old backups again. */
export const dismissAlarm = (id: number) =>
  send("POST", `/alarms/${String(id)}/dismiss`, {}, nothing);

export interface Overview {
  snapshots: number;
  sourceBytes: number;
  storedBytes: number | null;
  freeBytes: number | null;
  /** Set while the server cannot free space; names the damaged backup when deleting it helps. */
  sweepBlocked: { snapshotId: number | null } | null;
  /** The database was older than the backups: no job deletes any until somebody has looked. */
  retentionHeld: boolean;
  alarms: Alarm[];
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
  alarms: field(value, "alarms", optional(list(alarm))) ?? [],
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
      filesSkipped: field(past, "files_skipped", number),
      ...damagedOf(past),
      ...postponedOf(past),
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

/** What the store holds on one day; days nobody measured are missing. */
export interface StorageDay {
  /** As in `DayFigures`. */
  day: number;
  storedBytes: number;
  freeBytes: number | null;
}

export interface JobStorage {
  jobId: number;
  deviceId: number;
  snapshots: number;
  /** The size of the files in the newest backup, as they lie on the device. */
  latestBytes: number;
  /** What its backups have sent in the asked period. */
  bytesUploaded: number;
}

export interface StorageFigures {
  days: StorageDay[];
  jobs: JobStorage[];
}

export const fetchStorage = (days: number, offsetMinutes: number) =>
  get(
    `/statistics/storage${query({ days, offset_minutes: offsetMinutes })}`,
    (value): StorageFigures => ({
      days: field(
        value,
        "days",
        list((day) => ({
          day: field(day, "day", number),
          storedBytes: field(day, "stored_bytes", number),
          freeBytes: field(day, "free_bytes", optional(number)),
        })),
      ),
      jobs: field(
        value,
        "jobs",
        list((entry) => ({
          jobId: field(entry, "job_id", number),
          deviceId: field(entry, "device_id", number),
          snapshots: field(entry, "snapshots", number),
          latestBytes: field(entry, "latest_bytes", number),
          bytesUploaded: field(entry, "bytes_uploaded", number),
        })),
      ),
    }),
  );

// Commands

/** One of the last restores, for finding it again. */
export interface Restore {
  id: number;
  /** The backup it restores from. */
  snapshotId: number;
  jobName: string;
  snapshotAt: number;
  deviceId: number;
  deviceName: string;
  orderedAt: number;
  state: RunState;
  /** Files that were there already and stayed as they were. */
  kept: number;
  /** How far it is while it runs; `null` while it waits, when it is over, or without a word. */
  progress: RestoreProgress | null;
  /** Whether a boot stick wrote it: nobody ordered it here, and it does not say how far it is. */
  rescue: boolean;
  /** The disk the stick says it wrote; `null` until it says how it went. */
  rescueDisk: DiskId | null;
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
  deviceId: field(value, "device_id", number),
  deviceName: field(value, "device_name", text),
  orderedAt: field(value, "ordered_at", number),
  state: field(value, "state", oneOf(RUN_STATES)),
  kept: field(value, "kept", number),
  progress: field(value, "progress", optional(restoreProgress)),
  rescue: field(value, "rescue", optional(flag)) ?? false,
  rescueDisk: field(value, "rescue_disk", optional(diskId)),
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
  | { result: "failed"; message: string; reason?: Reason; warnings: Warning[] }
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
        ...reasonOf(value),
        warnings: field(value, "warnings", optional(list(warning))) ?? [],
      };
  }
};

export const commandStatus: Check<CommandStatus> = (value) => ({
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
export const entryType = oneOf(ENTRY_TYPES);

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
      type: field(entry, "type", entryType),
      size: field(entry, "size", optional(number)),
      modifiedMs: field(entry, "modified_ns", number) / 1e6,
    })),
  ),
  next: field(value, "next", optional(text)),
});

export const fetchFolder = (snapshot: number, path: string | null, after: string | null) =>
  getPatiently(`/snapshots/${String(snapshot)}/entries${query({ path, after })}`, snapshotFolder);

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
  getPatiently(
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

const REFUSALS = ["restoring", "kept", "locked"] as const;
export type Refusal = (typeof REFUSALS)[number];

export interface Deletion {
  deleted: number[];
  refused: { id: number; reason: Refusal }[];
}

/** At most this many in one request. */
export const MAX_DELETIONS = 1000;

export const removeSnapshots = (ids: number[]) =>
  send("POST", "/snapshots/delete", { ids }, (value): Deletion => ({
    deleted: field(value, "deleted", list(number)),
    refused: field(
      value,
      "refused",
      list((refused) => ({
        id: field(refused, "id", number),
        reason: field(refused, "reason", oneOf(REFUSALS)),
      })),
    ),
  }));

/** Keeps a backup under a name until `letSnapshotGo`; also changes the name. */
export const keepSnapshot = (id: number, label: string) =>
  send("PUT", `/snapshots/${String(id)}/keep`, { label }, nothing);

export const letSnapshotGo = (id: number) =>
  send("DELETE", `/snapshots/${String(id)}/keep`, {}, nothing);

/** One state of a file, in the newest backup that holds it. */
export interface FileVersion {
  snapshotId: number;
  jobId: number;
  backedUpAt: number;
  size: number;
  modifiedMs: number;
}

export interface FileVersions {
  versions: FileVersion[];
  /** The server stopped looking before the oldest backup. */
  more: boolean;
}

export const fetchVersions = (deviceId: number, path: string) =>
  getPatiently(
    `/devices/${String(deviceId)}/versions${query({ path })}`,
    (value): FileVersions => ({
      versions: field(
        value,
        "versions",
        list((version) => ({
          snapshotId: field(version, "snapshot_id", number),
          jobId: field(version, "job_id", number),
          backedUpAt: field(version, "backed_up_at", number),
          size: field(version, "size", number),
          modifiedMs: field(version, "modified_ns", number) / 1e6,
        })),
      ),
      more: field(value, "more", flag),
    }),
  );

/** At most this many paths in one restore. */
export const MAX_RESTORE_PATHS = 1000;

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
  /** The whole disk it goes to; `target` is then where the disk was seen last. */
  disk?: DiskId;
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
    {
      device_id: request.deviceId,
      target: request.target,
      overwrite: request.overwrite,
      ...(request.disk && { disk: diskBody(request.disk) }),
    },
    commandStatus,
  );
