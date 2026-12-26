// Everything that watches over the backups (ADR 0006, crates/hangar-backup-protocol/src/watch.rs):
// notices, the check of the store, the second copy and the second factor. Names are the server's.

import { get, nothing, send, withIdentity, type Answer, type Identity, type Shown } from "./api";
import { flag, list, number, object, oneOf, optional, tagged, text } from "./check";
import * as wire from "./wire";

/** What the server shows instead of a secret; sent back unchanged it keeps the one it has. */
export const SECRET_KEPT = wire.SECRET_KEPT;

// Notices

/** Those to choose from, in the order they are shown. */
export const NOTICE_EVENTS = [
  "backup_failed",
  "backup_gaps",
  "backup_overdue",
  "mass_change",
  "store_damaged",
  "copy_failed",
  "disk_low",
  "trial_failed",
  "quota_near",
  "folder_empty",
  "nothing_new",
  "server_update",
  "drill_due",
  "lock_raised",
  "lock_lowering",
  "clock_jumped",
  "rescue_code",
  "rescue_used",
  "password_known",
  "member_added",
  "backups_deleted",
  "copy_weakened",
  "backups_weakened",
  "member_access",
  "device_added",
  "trials_off",
  "passkey_added",
  "share_created",
] as const;
export type NoticeEvent = (typeof NOTICE_EVENTS)[number];
/** The server sends these by itself and takes neither as a choice. */
const NEVER_CHOSEN = ["notices_changed", "weekly"] as const;

const SECURITIES = wire.MailSecurity;

export interface MailChannel {
  type: "mail";
  host: string;
  port: number;
  security: (typeof SECURITIES)[number];
  user: string | null;
  password: string | null;
  from: string;
  to: string[];
}

export interface NtfyChannel {
  type: "ntfy";
  url: string;
  topic: string;
  token: string | null;
}

export interface WebhookChannel {
  type: "webhook";
  /** Shown shortened; sent back as shown it stays as it is. */
  url: string;
}

export type NoticeChannel = MailChannel | NtfyChannel | WebhookChannel;

export const MAX_CHANNELS = wire.MAX_CHANNELS;

export interface NoticeSettings {
  channels: NoticeChannel[];
  events: NoticeEvent[];
  overdueDays: number;
  /** The language the notices are written in. */
  language: string;
  /** When the report of the week goes out; `null` for none. */
  weekly: WeeklyReport | null;
}

/** By a clock `offsetMinutes` ahead of UTC, the one of the browser that chose it. */
export interface WeeklyReport {
  /** 1 for Monday to 7 for Sunday. */
  weekday: number;
  hour: number;
  offsetMinutes: number;
}

const weeklyReport = object<wire.WeeklyReport, WeeklyReport>((value) => ({
  weekday: value("weekday", number),
  hour: value("hour", number),
  offsetMinutes: value("offset_minutes", number),
}));

/** The same moment of the week by a clock with another offset, as after a change of summer time. */
export function weeklyAt(report: WeeklyReport, offsetMinutes: number): WeeklyReport {
  const shift = Math.round((offsetMinutes - report.offsetMinutes) / 60);
  const hours = ((report.weekday - 1) * 24 + report.hour + shift + 168) % 168;
  return { weekday: Math.floor(hours / 24) + 1, hour: hours % 24, offsetMinutes };
}

const channel = tagged<wire.NoticeChannel, "type", NoticeChannel>("type", {
  mail: (value) => ({
    type: "mail",
    host: value("host", text),
    port: value("port", number),
    security: value("security", oneOf(SECURITIES)),
    user: value("user", optional(text)),
    password: value("password", optional(text)),
    from: value("from", text),
    to: value("to", list(text)),
  }),
  ntfy: (value) => ({
    type: "ntfy",
    url: value("url", text),
    topic: value("topic", text),
    token: value("token", optional(text)),
  }),
  webhook: (value) => ({ type: "webhook", url: value("url", text) }),
});

const noticeSettings = object<wire.NoticeSettings, NoticeSettings>((value) => ({
  channels: value("channels", list(channel)),
  events: value("events", list(oneOf(NOTICE_EVENTS, NEVER_CHOSEN))),
  overdueDays: value("overdue_days", number),
  language: value("language", text),
  weekly: value("weekly", optional(weeklyReport)),
}));

const noticeBody = ({ overdueDays, weekly, ...settings }: NoticeSettings): wire.NoticeSettings => ({
  channels: settings.channels,
  events: settings.events,
  overdue_days: overdueDays,
  language: settings.language,
  weekly: weekly && {
    weekday: weekly.weekday,
    hour: weekly.hour,
    offset_minutes: weekly.offsetMinutes,
  },
});

export const fetchNotices = () => get("/notices", noticeSettings);

/** The password is asked for when the notices go somewhere else, when somebody is no longer told, or
 * no longer of who gets in. */
export const saveNotices = (settings: NoticeSettings, identity?: Identity) =>
  send(
    "PUT",
    "/notices",
    { ...noticeBody(settings), ...withIdentity(identity) } satisfies wire.NoticeSettings & Shown,
    nothing,
  );

const trialErrors = object<wire.NoticeTest, (string | null)[]>((value) =>
  value("errors", list(optional(text))),
);

/** Sends a trial notice through each channel and saves nothing. One entry per channel, `null` for
 * one that worked. The password is asked for when a channel is not among the saved ones. */
export const testNotices = (settings: NoticeSettings, identity?: Identity) =>
  send(
    "POST",
    "/notices/test",
    { ...noticeBody(settings), ...withIdentity(identity) } satisfies wire.NoticeSettings & Shown,
    trialErrors,
  );

/** Sends the report of the last 7 days now, by the settings that are saved. */
export const testWeekly = () => send("POST", "/notices/weekly/test", {}, trialErrors);

// The check of the store

export interface Progress {
  startedAt: number;
  checked: number;
  total: number;
}

const progress = object<wire.CheckProgress, Progress>((value) => ({
  startedAt: value("started_at", number),
  checked: value("checked", number),
  total: value("total", number),
}));

export interface CheckResult {
  startedAt: number;
  finishedAt: number;
  checked: number;
  bytes: number;
  /** Taken back from the second copy. */
  repaired: number;
  damaged: number;
  /** Backups that miss something; at most the newest 100. */
  snapshots: number[];
}

export interface CheckStatus {
  /** `null` checks only by hand. */
  everyDays: number | null;
  running: Progress | null;
  last: CheckResult | null;
}

const everyDaysOf = object<wire.CheckSettings, number | null>((value) =>
  value("every_days", optional(number)),
);

export const fetchCheck = () =>
  get(
    "/check",
    object<wire.CheckStatus, CheckStatus>((value) => ({
      everyDays: value("settings", everyDaysOf),
      running: value("running", optional(progress)),
      last: value(
        "last",
        optional(
          object<wire.CheckResult, CheckResult>((last) => ({
            startedAt: last("started_at", number),
            finishedAt: last("finished_at", number),
            checked: last("checked", number),
            bytes: last("bytes", number),
            repaired: last("repaired", number),
            damaged: last("damaged", number),
            snapshots: last("snapshots", list(number)),
          })),
        ),
      ),
    })),
  );

/** What the last check found damaged and nothing has healed since. */
export interface Damage {
  parts: number;
  /** The backups that miss something; at most the newest 100. */
  backups: ReadonlySet<number>;
  /** When the check that found it ended; `null` without damage. */
  foundAt: number | null;
}

export const NO_DAMAGE: Damage = { parts: 0, backups: new Set(), foundAt: null };

export async function fetchDamage(): Promise<Answer<Damage>> {
  const check = await fetchCheck();
  if (!check.ok) {
    // A server that knows no check has found nothing.
    return check.error === "not_found" ? { ok: true, value: NO_DAMAGE } : check;
  }
  const { last } = check.value;
  if (last === null || last.damaged === 0) return { ok: true, value: NO_DAMAGE };
  return {
    ok: true,
    value: {
      parts: last.damaged,
      backups: new Set(last.snapshots),
      foundAt: last.finishedAt,
    },
  };
}

export const saveCheck = (everyDays: number | null) =>
  send("PUT", "/check", { every_days: everyDays } satisfies wire.CheckSettings, nothing);

export const startCheck = () => send("POST", "/check/start", {}, nothing);

// The second copy

export interface BucketTarget {
  type: "s3";
  endpoint: string;
  region: string;
  bucket: string;
  prefix: string;
  accessKey: string;
  secretKey: string;
}

export type CopyTarget = { type: "folder" } | BucketTarget;

export interface CopySettings {
  /** `null` keeps no copy; what was copied stays where it is. */
  target: CopyTarget | null;
  keepDeletedDays: number;
}

const COPY_ERRORS = wire.CopyError;
export type CopyError = (typeof COPY_ERRORS)[number];

export interface CopyLowering {
  days: number;
  from: number;
}

export interface CopyStatus {
  settings: CopySettings;
  /** Whether the server was started with a folder for it. */
  folderAvailable: boolean;
  running: Progress | null;
  /** The server has yet to say what lies at the place. */
  looking: boolean;
  /** When the copy held everything for the last time. */
  completeAt: number | null;
  snapshots: number;
  error: CopyError | null;
  /** What was deleted before `from` still stays for as many days as it did then. */
  lowering: CopyLowering | null;
}

const copyTarget = tagged<wire.CopyTarget, "type", CopyTarget>("type", {
  folder: () => ({ type: "folder" }),
  s3: (value) => ({
    type: "s3",
    endpoint: value("endpoint", text),
    region: value("region", text),
    bucket: value("bucket", text),
    prefix: value("prefix", optional(text)) ?? "",
    accessKey: value("access_key", text),
    secretKey: value("secret_key", text),
  }),
});

export const fetchCopy = () =>
  get(
    "/copy",
    object<wire.CopyStatus, CopyStatus>((value) => ({
      settings: value(
        "settings",
        object<wire.CopySettings, CopySettings>((settings) => ({
          target: settings("target", optional(copyTarget)),
          keepDeletedDays: settings("keep_deleted_days", number),
        })),
      ),
      folderAvailable: value("folder_available", flag),
      running: value("running", optional(progress)),
      looking: value("looking", flag),
      completeAt: value("complete_at", optional(number)),
      snapshots: value("snapshots", number),
      error: value("error", optional(oneOf(COPY_ERRORS))),
      lowering: value(
        "lowering",
        optional(
          object<wire.CopyLowering, CopyLowering>((lowering) => ({
            days: lowering("days", number),
            from: lowering("from", number),
          })),
        ),
      ),
    })),
  );

/** The password is asked for when the copy leaves its place or keeps what was deleted for less long. */
export const saveCopy = ({ target, keepDeletedDays }: CopySettings, identity?: Identity) =>
  send(
    "PUT",
    "/copy",
    {
      target:
        target?.type === "s3"
          ? {
              type: target.type,
              endpoint: target.endpoint,
              region: target.region,
              bucket: target.bucket,
              prefix: target.prefix,
              access_key: target.accessKey,
              secret_key: target.secretKey,
            }
          : target,
      keep_deleted_days: keepDeletedDays,
      ...withIdentity(identity),
    } satisfies wire.CopySettings & Shown,
    nothing,
  );

/** Marks an empty place as the one of this server; without the mark nothing is ever written. */
export const prepareCopy = () => send("POST", "/copy/prepare", {}, nothing);

export const startCopy = () => send("POST", "/copy/start", {}, nothing);

// The second factor

export interface SecondFactor {
  enabled: boolean;
  recoveryCodesLeft: number;
}

export const fetchSecondFactor = () =>
  get(
    "/second-factor",
    object<wire.SecondFactor, SecondFactor>((value) => ({
      enabled: value("enabled", flag),
      recoveryCodesLeft: value("recovery_codes_left", number),
    })),
  );

export interface SecondFactorSecret {
  secret: string;
  /** What the QR code holds. */
  uri: string;
}

export const beginSecondFactor = (password: string) =>
  send(
    "POST",
    "/second-factor/begin",
    { password } satisfies wire.PasswordRequest,
    object<wire.SecondFactorSecret, SecondFactorSecret>((value) => ({
      secret: value("secret", text),
      uri: value("uri", text),
    })),
  );

/** Turns it on; the answer holds the recovery codes, this one time. */
export const confirmSecondFactor = (code: string) =>
  send(
    "POST",
    "/second-factor/confirm",
    { code } satisfies wire.SecondFactorCode,
    object<wire.RecoveryCodes, string[]>((value) => value("codes", list(text))),
  );

export const disableSecondFactor = (password: string, code: string) =>
  send("POST", "/second-factor/disable", { password, code } satisfies wire.LoginRequest, nothing);
