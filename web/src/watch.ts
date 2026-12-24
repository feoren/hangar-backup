// Everything that watches over the backups (ADR 0006, crates/hangar-backup-protocol/src/watch.rs):
// notices, the check of the store, the second copy and the second factor. Names are the server's.

import { get, nothing, send, withIdentity, type Answer, type Identity } from "./api";
import { field, flag, list, number, oneOf, optional, text, type Check } from "./check";

/** What the server shows instead of a secret; sent back unchanged it keeps the one it has. */
export const SECRET_KEPT = "********";

// Notices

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
] as const;
export type NoticeEvent = (typeof NOTICE_EVENTS)[number];

const SECURITIES = ["tls", "starttls"] as const;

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

export const MAX_CHANNELS = 10;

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

const weeklyReport: Check<WeeklyReport> = (value) => ({
  weekday: field(value, "weekday", number),
  hour: field(value, "hour", number),
  offsetMinutes: field(value, "offset_minutes", number),
});

/** The same moment of the week by a clock with another offset, as after a change of summer time. */
export function weeklyAt(report: WeeklyReport, offsetMinutes: number): WeeklyReport {
  const shift = Math.round((offsetMinutes - report.offsetMinutes) / 60);
  const hours = ((report.weekday - 1) * 24 + report.hour + shift + 168) % 168;
  return { weekday: Math.floor(hours / 24) + 1, hour: hours % 24, offsetMinutes };
}

const channel: Check<NoticeChannel> = (value) => {
  const type = field(value, "type", oneOf(["mail", "ntfy", "webhook"] as const));
  switch (type) {
    case "mail":
      return {
        type,
        host: field(value, "host", text),
        port: field(value, "port", number),
        security: field(value, "security", oneOf(SECURITIES)),
        user: field(value, "user", optional(text)),
        password: field(value, "password", optional(text)),
        from: field(value, "from", text),
        to: field(value, "to", list(text)),
      };
    case "ntfy":
      return {
        type,
        url: field(value, "url", text),
        topic: field(value, "topic", text),
        token: field(value, "token", optional(text)),
      };
    case "webhook":
      return { type, url: field(value, "url", text) };
  }
};

const noticeSettings: Check<NoticeSettings> = (value) => ({
  channels: field(value, "channels", list(channel)),
  events: field(value, "events", list(oneOf(NOTICE_EVENTS))),
  overdueDays: field(value, "overdue_days", number),
  language: field(value, "language", text),
  weekly: field(value, "weekly", optional(weeklyReport)),
});

const noticeBody = ({ overdueDays, weekly, ...settings }: NoticeSettings) => ({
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
  send("PUT", "/notices", { ...noticeBody(settings), ...withIdentity(identity) }, nothing);

const trialErrors: Check<(string | null)[]> = (value) =>
  field(value, "errors", list(optional(text)));

/** Sends a trial notice through each channel and saves nothing. One entry per channel, `null` for
 * one that worked. The password is asked for when a channel is not among the saved ones. */
export const testNotices = (settings: NoticeSettings, identity?: Identity) =>
  send(
    "POST",
    "/notices/test",
    { ...noticeBody(settings), ...withIdentity(identity) },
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

const progress: Check<Progress> = (value) => ({
  startedAt: field(value, "started_at", number),
  checked: field(value, "checked", number),
  total: field(value, "total", number),
});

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

export const fetchCheck = () =>
  get("/check", (value): CheckStatus => ({
    everyDays: field(value, "settings", (settings) =>
      field(settings, "every_days", optional(number)),
    ),
    running: field(value, "running", optional(progress)),
    last: field(
      value,
      "last",
      optional((last) => ({
        startedAt: field(last, "started_at", number),
        finishedAt: field(last, "finished_at", number),
        checked: field(last, "checked", number),
        bytes: field(last, "bytes", number),
        repaired: field(last, "repaired", number),
        damaged: field(last, "damaged", number),
        snapshots: field(last, "snapshots", list(number)),
      })),
    ),
  }));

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
  send("PUT", "/check", { every_days: everyDays }, nothing);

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

const COPY_ERRORS = [
  "not_prepared",
  "foreign",
  "unreachable",
  "refused",
  "full",
  "failed",
] as const;
export type CopyError = (typeof COPY_ERRORS)[number];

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
  lowering: { days: number; from: number } | null;
}

const copyTarget: Check<CopyTarget> = (value) => {
  const type = field(value, "type", oneOf(["folder", "s3"] as const));
  return type === "folder"
    ? { type }
    : {
        type,
        endpoint: field(value, "endpoint", text),
        region: field(value, "region", text),
        bucket: field(value, "bucket", text),
        prefix: field(value, "prefix", optional(text)) ?? "",
        accessKey: field(value, "access_key", text),
        secretKey: field(value, "secret_key", text),
      };
};

export const fetchCopy = () =>
  get("/copy", (value): CopyStatus => ({
    settings: field(value, "settings", (settings) => ({
      target: field(settings, "target", optional(copyTarget)),
      keepDeletedDays: field(settings, "keep_deleted_days", number),
    })),
    folderAvailable: field(value, "folder_available", flag),
    running: field(value, "running", optional(progress)),
    looking: field(value, "looking", flag),
    completeAt: field(value, "complete_at", optional(number)),
    snapshots: field(value, "snapshots", number),
    error: field(value, "error", optional(oneOf(COPY_ERRORS))),
    lowering: field(
      value,
      "lowering",
      optional((lowering) => ({
        days: field(lowering, "days", number),
        from: field(lowering, "from", number),
      })),
    ),
  }));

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
    },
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
  get("/second-factor", (value): SecondFactor => ({
    enabled: field(value, "enabled", flag),
    recoveryCodesLeft: field(value, "recovery_codes_left", number),
  }));

export interface SecondFactorSecret {
  secret: string;
  /** What the QR code holds. */
  uri: string;
}

export const beginSecondFactor = (password: string) =>
  send("POST", "/second-factor/begin", { password }, (value): SecondFactorSecret => ({
    secret: field(value, "secret", text),
    uri: field(value, "uri", text),
  }));

/** Turns it on; the answer holds the recovery codes, this one time. */
export const confirmSecondFactor = (code: string) =>
  send("POST", "/second-factor/confirm", { code }, (value) => field(value, "codes", list(text)));

export const disableSecondFactor = (password: string, code: string) =>
  send("POST", "/second-factor/disable", { password, code }, nothing);
