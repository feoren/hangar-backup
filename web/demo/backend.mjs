// The answers of an invented server, for the README screenshots and for the demo (web/demo). It
// keeps to docs/http-api.md, holds everything in memory and needs nothing but its clock: what is
// started runs for a few seconds and ends well.
import * as data from "./data.mjs";
import { cover, measure } from "./measure.mjs";

const MB = 1e6;
const GB = 1e9;
const HOOKS = {
  windows: {
    names: ["mail-start.ps1", "mail-stop.ps1"],
    folder: "C:\\Program Files\\Hangar Backup\\data\\hooks",
  },
  linux: { names: ["mail-start.sh", "mail-stop.sh"], folder: "/var/lib/hangar-backup-agent/hooks" },
  macos: {
    names: ["mail-start.sh", "mail-stop.sh"],
    folder: "/Library/Application Support/Hangar Backup/data/hooks",
  },
};
/** How long something started by hand takes here, in seconds. */
const TAKES = { run: 12, restore: 6, check: 14, copy: 14, trial: 5, update: 9 };
/** A run that was held for longer is made again after the pause (docs/http-api.md, "Pause"). */
const LONGEST_HOLD = 2 * 3_600;

const ok = (body = null) => ({ status: 200, body });
const refused = (status, code) => ({ status, body: { code } });
/** A recipient of notices as the server shows it. */
const withoutSecret = (channel) => ({
  ...channel,
  ...(channel.password && { password: "********" }),
  ...(channel.token && { token: "********" }),
});
/** What nobody turns off without showing the password, not even before there is a channel. */
const GUARDED = [
  "lock_raised",
  "lock_lowering",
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
];
/** Whether a rule for old backups keeps fewer than the one before; without any it keeps all. */
const keepsFewer = (before, after) => {
  const fields = ["keep_last", "keep_days"];
  if (fields.every((name) => after[name] === null)) return false;
  if (fields.every((name) => before[name] === null)) return true;
  return fields.some((name) => before[name] !== null && (after[name] ?? 0) < before[name]);
};
/** The longest time in minutes between two planned backups, Infinity without a schedule. */
const longestWait = (schedules) => {
  const times = schedules
    .flatMap(({ weekdays, minute }) => weekdays.map((day) => day * 1440 + minute))
    .sort((a, b) => a - b);
  if (times.length === 0) return Infinity;
  return Math.max(...times.map((time, at) => time - (times[at - 1] ?? times.at(-1) - 7 * 1440)));
};
/** Whether a job that is on backs up at most half as often, or no longer when its drive is there. */
const isMuchRarer = (before, after) =>
  before.enabled &&
  after.enabled &&
  ((before.schedules.length > 0 &&
    longestWait(after.schedules) >= longestWait(before.schedules) * 2) ||
    (Boolean(before.on_connect) &&
      (before.on_connect.volume !== after.on_connect?.volume ||
        after.on_connect.every_hours >= before.on_connect.every_hours * 2)));
/** Whether a job lost a folder or one of its programs, has another one, leaves out more or runs much more rarely. */
const coversLess = (before, after) =>
  before.paths.some((path) => !after.paths.includes(path)) ||
  after.excludes.some((pattern) => !before.excludes.includes(pattern)) ||
  ["before", "after"].some(
    (when) => before.hooks?.[when] && before.hooks[when] !== after.hooks?.[when],
  ) ||
  isMuchRarer(before, after);
const NOT_FOUND = refused(404, "not_found");
/** What a member may ask for (docs/http-api.md, "Members"). Everything else is the admin's. */
const OPEN_TO_MEMBERS = [
  "GET /session",
  "POST /login",
  "POST /join",
  "POST /logout",
  "POST /tickets",
  "POST /password",
  "GET /second-factor",
  "POST /second-factor/begin",
  "POST /second-factor/confirm",
  "POST /second-factor/disable",
  "GET /passkeys",
  "POST /passkeys/begin",
  "POST /passkeys",
  "DELETE /passkeys/#",
  "GET /overview",
  "GET /devices",
  "GET /jobs",
  "GET /runs",
  "GET /runs/#",
  "GET /snapshots/#/entries",
  "GET /snapshots/#/search",
  "GET /snapshots/#/file",
  "GET /snapshots/#/changes",
  "GET /snapshots/#/preview",
  "GET /snapshots/#/zip",
  "POST /snapshots/#/restore",
  "GET /devices/#/search",
  "GET /devices/#/versions",
  "GET /restores",
  "GET /restores/#",
  "GET /commands/#",
  "POST /commands/#/cancel",
];
const DRILL_STEPS = ["key", "copy", "restore", "stick", "sheet"];
const RECOVERY_KEY = "7QXM-4KTB-9HRC-2WNP-6VJD-8FLG-3YAS-5EUZ";
/** So many wrong passwords end a link. */
const SHARE_GUESSES = 20;
/** What a passkey is made or used with; any will do here. */
const CHALLENGE = "ZGVtbw";
/** What the interface keeps for its tab; nothing here asks for it. */
const SECRET = "demo";
/** An invite counts that long, in seconds. */
const INVITED_FOR = 86_400;
/** What a HEAD may ask before a download, with the code of a refusal in a header. */
const DOWNLOADS = /\/snapshots\/\d+\/(image\/)?(file|zip)$/;
const DEMO_FILE = { type: "application/octet-stream", text: "Demo" };
const DEMO_EXPORT = { type: "application/octet-stream", text: "Demo" };
const DEMO_ZIP = { type: "application/zip", text: "Demo" };
const found = (body) => (body ? ok(body) : NOT_FOUND);

const CODES = [
  "4KTM-9QXW",
  "B7RD-2HNC",
  "HX3P-6VJL",
  "JW8F-M4TQ",
  "KC5N-R7YB",
  "NP2G-8DXH",
  "QT6V-3LWM",
  "RY9B-5FKJ",
  "V4HC-7PNG",
  "XM8L-2TRD",
];

/**
 * `clock` gives the seconds since 1970, `alarms` whether there is something to look at when it
 * starts: a backup that looks wrong, a pause, a limit that is nearly reached and newer agents,
 * `damaged` the backups the last check found damaged, `members` whether there are users beside the
 * admin, `as` the name of the one who is signed in, `lockDays` the lock period,
 * `disks` whether a whole disk is backed up, `fresh` a server that was just set up: no computer until
 * the first invite, `live` whether a long backup is on its way, `runSeconds` how long one takes.
 * `host` the name passkeys belong to (`null` for a server without one), `concerns` whether a folder
 * is suddenly empty, `newer` the version of a newer server ("0.5.0-1200", or without its build), `drill` what of the emergency drill is
 * different from the calm start.
 * `answer` returns `undefined` for a request this server does not know; `file` stands for bytes.
 */
export function createBackend({
  clock,
  offsetMinutes = 0,
  version,
  alarms = false,
  damaged = [],
  members: withMembers = false,
  as = null,
  lockDays = null,
  disks = false,
  groups = false,
  fresh = false,
  live = false,
  runSeconds = TAKES.run,
  host = "backup.example.org",
  newer = null,
  concerns: quiet = false,
  drill: drilled = {},
}) {
  const made = data.makeData({ now: clock(), offsetMinutes, version, disks });
  const { devices, jobs, opened } = made;
  let { runs, restores } = made;
  let signedIn = true;
  let open = alarms ? [made.alarm] : [];
  /** What goes on, each with the time it ends and what is true from then on. */
  let going = [];
  const restored = { result: "restored", files: 412, bytes: 1.9 * GB, kept: 0, failed: 0 };
  const commands = new Map(
    restores.map(({ id, rescue_disk: disk }) => [
      id,
      { ...restored, ...(disk && { files: 1, bytes: disk.bytes }), warnings: [] },
    ]),
  );
  let nextId = runs[0].id + 1000;
  let keySaved = !fresh;
  /** It connects as soon as somebody made an invite. */
  const newcomer = fresh ? { ...devices[0], quota: { bytes: null } } : null;
  if (fresh) {
    devices.length = 0;
    jobs.length = 0;
    [runs, restores] = [[], []];
  }

  let { members, deeds } = withMembers ? made.people : { members: [], deeds: [] };
  /** Who is signed in; `null` for the admin. */
  let user = members.find(({ name }) => name === as) ?? null;
  const factors = new Map();
  const NO_FACTOR = { enabled: false, recovery_codes_left: 0 };
  const factorOf = (id) => {
    if (!factors.has(id)) {
      const on = members.find((member) => member.id === id)?.second_factor;
      factors.set(id, on ? { enabled: true, recovery_codes_left: 9 } : { ...NO_FACTOR });
    }
    return factors.get(id);
  };
  const factor = () => factorOf(user?.id ?? null);
  const withFactor = (member) => ({ ...member, second_factor: factorOf(member.id).enabled });
  /** Which command belongs to which member. */
  const ordered = new Map(restores.map(({ id }) => [id, null]));

  /** What has a link, with its token and password: the server itself keeps only what proves them. */
  let shares = [];
  /** The passkeys with whose they are; `null` is the admin. */
  let passkeys = [
    { owner: null, name: "Windows", created_at: 40, last_used_at: 0.1 },
    { owner: null, name: "iPhone", created_at: 12, last_used_at: null },
  ].map((one, at) => ({
    ...one,
    id: at + 1,
    created_at: clock() - one.created_at * 86_400,
    last_used_at: one.last_used_at && clock() - one.last_used_at * 86_400,
  }));
  const asPasskey = (key) => ({ ...key, owner: undefined });
  const ownPasskeys = () => passkeys.filter(({ owner }) => owner === (user?.id ?? null));
  /** The files to take along that nobody fetched yet, by their ticket. */
  const exported = new Set();
  let concerns = quiet ? made.concerns : [];
  const drill = {
    every_days: 180,
    last_at: clock() - 35 * 86_400,
    since: clock() - 90 * 86_400,
    done: [],
    skipped: [],
    ...drilled,
  };
  const drillStatus = () => ({
    every_days: drill.every_days,
    last_at: drill.last_at,
    due_at:
      drill.every_days === null ? null : (drill.last_at ?? drill.since) + drill.every_days * 86_400,
    done: drill.done,
    skipped: drill.skipped,
  });
  function drillStep(step, skipped = false) {
    drill.skipped = DRILL_STEPS.filter((one) =>
      one === step ? skipped : drill.skipped.includes(one),
    );
    drill.done = DRILL_STEPS.filter((one) => one === step || drill.done.includes(one));
    if (drill.done.length === DRILL_STEPS.length) {
      Object.assign(drill, { last_at: clock(), done: [], skipped: [] });
    }
    return ok(drillStatus());
  }
  const [newerVersion = null, newerBuild] = newer?.split("-") ?? [];
  const newerParts = (looks) => ({
    newer: looks ? newerVersion : null,
    build: looks && newerBuild ? Number(newerBuild) : null,
  });
  const news = {
    looks: newer !== null,
    checked_at: newer === null ? null : clock() - 5 * 3_600,
    failed: false,
    ...newerParts(true),
  };

  function note(deed, about = null, count = null, member = user?.name ?? null) {
    record(member === null ? "admin" : "member", deed, about, count, member);
  }

  function record(role, deed, about, count, member) {
    deeds = [{ id: (nextId += 1), at: clock(), role, member, deed, about, count }, ...deeds];
  }

  const lock = { days: lockDays, lowering: null };
  /** From when on a backup may be deleted, or `null` when it may be. */
  const lockedUntil = (run) => {
    if (lock.days === null || !run.restorable) return null;
    const until = run.finished_at + lock.days * 86_400;
    return until > clock() ? until : null;
  };
  /** The refusal for what holds locked backups. */
  const heldByLock = (some) => {
    const until = Math.max(0, ...some.map((run) => lockedUntil(run) ?? 0));
    return until > 0 ? { status: 409, body: { code: "locked", until } } : undefined;
  };

  let notices = {
    channels: [
      {
        type: "mail",
        host: "smtp.example.org",
        port: 465,
        security: "tls",
        user: "backup@example.org",
        password: "********",
        from: "backup@example.org",
        to: ["alex@example.org"],
      },
      { type: "ntfy", url: "https://ntfy.sh", topic: "backup-k7qm2xr9", token: null },
    ],
    events: [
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
    ],
    overdue_days: 3,
    language: "en",
    weekly: { weekday: 1, hour: 8, offset_minutes: offsetMinutes },
  };
  const stored = () => data.storedBy(runs);
  const usedBy = (id) => data.storedBy(runs.filter((run) => run.device_id === id));
  for (const device of devices) {
    device.quota = { bytes: null };
    device.look = data.lookOf(device.id, groups);
  }
  const kept = () => runs.filter((run) => run.restorable);
  const check = {
    settings: { every_days: 30 },
    last: {
      started_at: clock() - 9 * 86_400 - 2_900,
      finished_at: clock() - 9 * 86_400,
      checked: 148_230,
      bytes: Math.round(stored() * 0.97),
      repaired: 0,
      damaged: damaged.length,
      snapshots: damaged,
    },
  };
  const copy = {
    settings: { target: { type: "folder" }, keep_deleted_days: 30 },
    folder_available: true,
    complete_at: clock() - 40 * 60,
    snapshots: kept().length,
    error: null,
    lowering: null,
  };
  const trials = { settings: { every_days: 7 }, jobs: made.trials };
  /** What each device said last about its folders, in milliseconds, and what nobody wants to see. */
  const seen = new Map(devices.map(({ id }) => [id, (clock() - 3 * 3_600) * 1000]));
  const hidden = new Map();
  /** What was answered to a move, by the id of its request. */
  const moves = new Map();

  /** Where a password is asked for, the second factor is as well. */
  const codeMissing = ({ code }) => {
    if (!factor().enabled || /^\d{6}$/.test(code) || CODES.includes(code)) return undefined;
    return refused(401, code ? "code" : "code_needed");
  };

  /** The first request goes without: the password is asked for, then the code. */
  const notShown = (body) => (body.password ? codeMissing(body) : refused(403, "wrong_password"));
  /** `body` without what only shows who sent it. */
  const settingsOf = (body) =>
    Object.fromEntries(
      Object.entries(body).filter(([name]) => name !== "password" && name !== "code"),
    );
  /** The same for the same fields, whichever came first. */
  const inOrder = (some) => JSON.stringify(some && Object.entries(some).sort());
  /** Whether a channel is not among the saved ones: nothing goes there with a session alone. */
  const goesElsewhere = (wanted) => {
    const known = notices.channels.map(inOrder);
    return wanted.channels.some((one) => !known.includes(inOrder(one)));
  };
  /** Whether somebody hears of less than before, or later. */
  const tellsLess = (wanted) => {
    const goals = wanted.channels.map(inOrder);
    const gone = (event) => notices.events.includes(event) && !wanted.events.includes(event);
    return (
      notices.channels.some((one) => !goals.includes(inOrder(one))) ||
      GUARDED.some(gone) ||
      (notices.channels.length > 0 &&
        (notices.events.some(gone) ||
          (notices.weekly !== null && !wanted.weekly) ||
          wanted.overdue_days > notices.overdue_days))
    );
  };
  const placeOf = (target) =>
    JSON.stringify(target && [target.type, target.endpoint, target.bucket, target.prefix]);

  const places = (id) => data.suggestions(id, jobs, hidden.get(id) ?? [], seen.get(id));
  /** As a list shows a run: damage only where there is some, the reason only on its own page. */
  const listed = (run) => ({
    ...run,
    message: null,
    reason: undefined,
    ...(run.state === "failed" && run.reason?.code === "paused" && { postponed: true }),
    warnings: undefined,
    ...(run.restorable && check.last.snapshots.includes(run.id) && { damaged: true }),
    ...(lockedUntil(run) !== null && { locked_until: lockedUntil(run) }),
  });
  /** As the server tells apart for a filter; `null` is neither, such as one that runs. */
  const resultOf = (run) => {
    const { damaged, postponed } = listed(run);
    if (run.restorable && damaged) return "trouble";
    if (run.state === "failed") return postponed ? null : "trouble";
    if (!run.restorable) return null;
    return run.state === "succeeded" || run.stats.files_skipped === 0 ? "complete" : "trouble";
  };
  const jobOf = (id) => jobs.find((job) => job.id === id);
  const deviceOf = (id) => devices.find((device) => device.id === id);
  const runOf = (id) => runs.find((run) => run.id === id);
  const active = (what) => going.find((one) => one.what === what);

  function begin(what, details) {
    const entry = {
      what,
      from: clock(),
      until: clock() + (what === "run" ? runSeconds : TAKES[what]),
      ...details,
    };
    going.push(entry);
    return entry;
  }
  const share = ({ from, until, heldAt }) =>
    Math.min(1, Math.max(0, ((heldAt ?? clock()) - from) / (until - from)));
  const heldOn = (device) =>
    going.filter((one) => one.heldAt !== undefined && one.run.device_id === device.id);

  function pause(device, minutes, by = "admin", since = clock()) {
    const until = minutes === null ? null : (since + minutes * 60) * 1000;
    device.pause = { since_ms: since * 1000, until_ms: until, by };
    for (const one of going) {
      if (one.run?.device_id !== device.id || one.heldAt !== undefined) continue;
      one.heldAt = clock();
      one.run.held = true;
    }
  }
  function goOn(device) {
    delete device.pause;
    for (const one of heldOn(device)) {
      const waited = clock() - one.heldAt;
      one.from += waited;
      one.until += waited;
      delete one.heldAt;
      delete one.run.held;
    }
  }
  /** Held for too long, a run ends and is made again after the pause. */
  function giveUp(one) {
    going.splice(going.indexOf(one), 1);
    const run = { ...one.run };
    delete run.held;
    delete run.expected;
    runs = [
      {
        ...run,
        state: "failed",
        finished_at: clock(),
        current_path: null,
        message: "the backups of the computer are paused",
        reason: { code: "paused" },
      },
      ...runs,
    ];
    commands.set(one.command, { result: "failed", message: "paused", warnings: [] });
  }
  /** What is over is carried out, in the order it ended. */
  function settle() {
    for (const device of devices) {
      if (device.pause?.until_ms && device.pause.until_ms <= clock() * 1000) goOn(device);
      for (const one of heldOn(device)) if (clock() - one.heldAt > LONGEST_HOLD) giveUp(one);
    }
    const isOver = ({ until, heldAt }) => heldAt === undefined && until <= clock();
    const over = going.filter(isOver);
    going = going.filter((one) => !isOver(one));
    for (const one of over) one.done();
  }
  function progress(what) {
    const entry = active(what);
    if (!entry) return null;
    const total = 151_400;
    return { started_at: entry.from, checked: Math.round(total * share(entry)), total };
  }

  function backUp(job, kind) {
    const device = deviceOf(job.device_id);
    const last = runs.find((run) => run.job_id === job.id && run.restorable);
    const size = last?.stats.bytes ?? job.image?.disk?.bytes ?? 3.2 * GB;
    const files = last?.stats.files ?? (job.image ? 1 : 4_120);
    const read = kind === "full" ? size : 340 * MB;
    const run = {
      id: (nextId += 1),
      job_id: job.id,
      job_name: job.name,
      device_id: device.id,
      device_name: device.name,
      kind: last ? kind : "full",
      trigger: "manual",
      state: "running",
      started_at: clock(),
      finished_at: null,
      stats: {
        files: 0,
        folders: 0,
        bytes: 0,
        files_read: 0,
        bytes_read: 0,
        bytes_uploaded: 0,
        files_skipped: 0,
      },
      current_path: job.image?.source ?? `${job.paths[0]}/Notes.docx`,
      ...(job.image && { image: true }),
      message: null,
      restorable: false,
      warnings: [],
      // An image is read in full; of files the server knows what the last backup had.
      expected: { files, bytes: job.image ? read : size, heard_ms: clock() * 1000 },
    };
    const amount = (part) => ({
      files: Math.round(files * part),
      folders: Math.round((files / 14) * part),
      bytes: Math.round(size * part),
      files_read: Math.round((kind === "full" ? files : Math.min(files, 210)) * part),
      bytes_read: Math.round(read * part),
      bytes_uploaded: Math.round((last ? 210 * MB : size * 0.8) * part),
      files_skipped: 0,
    });
    const entry = begin("run", {
      job: job.id,
      run,
      progress: () => {
        Object.assign(run, { stats: amount(share(entry)) });
        run.expected.heard_ms = clock() * 1000;
      },
      done: () => {
        Object.assign(run, {
          state: "succeeded",
          stats: amount(1),
          finished_at: entry.until,
          current_path: null,
          restorable: true,
        });
        delete run.expected;
        runs = [run, ...runs];
        commands.set(entry.command, { result: "done" });
      },
    });
    return entry;
  }

  /** The newer agent takes the place of the old one, as soon as the computer is there. */
  function updateAgent(device) {
    const id = (nextId += 1);
    commands.set(id, null);
    device.update.order = { state: "waiting" };
    if (device.online) {
      begin("update", {
        command: id,
        done: () => {
          Object.assign(device, { agent_version: device.update.version, update: null });
          commands.set(id, { result: "done" });
        },
      });
    }
    return ok({ id, result: null });
  }

  function restoreFrom(run, body) {
    const files = body.paths?.length ? body.paths.length * 7 : run.stats.files;
    const bytes = body.paths?.length ? files * 1.3 * MB : run.stats.bytes;
    const restore = {
      id: (nextId += 1),
      snapshot_id: run.id,
      job_name: run.job_name,
      snapshot_at: run.started_at,
      device_id: body.device_id ?? run.device_id,
      device_name: deviceOf(body.device_id ?? run.device_id)?.name ?? run.device_name,
      ordered_at: clock(),
      state: "running",
      kept: 0,
      progress: null,
    };
    const amount = (part) => ({
      files: Math.round(files * part),
      bytes: Math.round(bytes * part),
      kept: 0,
      failed: 0,
    });
    restores = [restore, ...restores];
    commands.set(restore.id, null);
    ordered.set(restore.id, user?.id ?? null);
    note("restored", `${run.job_name}, ${run.device_name}`);
    const entry = begin("restore", {
      snapshot: run.id,
      command: restore.id,
      stop: () => {
        Object.assign(restore, { state: "cancelled", progress: null });
      },
      progress: () => {
        restore.progress = { ...amount(share(entry)), total_files: files, total_bytes: bytes };
      },
      done: () => {
        Object.assign(restore, { state: "succeeded", progress: null });
        commands.set(restore.id, { result: "restored", ...amount(1), warnings: [] });
      },
    });
    return ok({ id: restore.id, result: null });
  }

  function tryRestore(job) {
    const newest = runs.find((run) => run.job_id === job.id && run.restorable);
    if (!newest) return refused(409, "no_backup");
    const command = (nextId += 1);
    commands.set(command, null);
    begin("trial", {
      command,
      done: () => {
        const result = { files: 5, bytes: 43 * MB, failed: 0 };
        commands.set(command, { result: "restored", ...result, kept: 0, warnings: [] });
        trials.jobs = [
          ...trials.jobs.filter((one) => one.job_id !== job.id),
          {
            job_id: job.id,
            snapshot_id: newest.id,
            finished_at: clock(),
            ...result,
            message: null,
          },
        ];
      },
    });
    return ok({ id: command, result: null });
  }

  /** What the image of a disk holds at the place that is asked for, or why nothing comes out. */
  function fromImage(id, query, answer) {
    const run = runOf(id);
    if (!run) return NOT_FOUND;
    if (!run.image) return refused(409, "not_image");
    const place = data.inImage(Number(query.get("partition")), query.get("path") ?? "");
    if (!place.code) return answer(place);
    return refused(place.code === "not_found" ? 404 : 409, place.code);
  }

  /** An image, or a whole disk, goes back in one piece. */
  function restoreImage(run, body) {
    if (!run.image) return refused(409, "not_image");
    const device = deviceOf(body.device_id);
    if (!device?.can_disks) return refused(409, "unsupported");
    if (body.disk) {
      const disk = data.DISKS[device.id]?.find(({ id }) => id.serial === body.disk.serial);
      if (!disk || disk.no_restore || disk.id.bytes < run.stats.bytes || !body.overwrite) {
        return refused(422, "target");
      }
    }
    return restoreFrom(run, { device_id: device.id });
  }

  /** New jobs on another device, off until the files of the newest backups are there. */
  function move(from, { to_device: to, jobs: moved, folder, restore }) {
    const old = moved.map(jobOf);
    const fits = deviceOf(to)?.platform === deviceOf(from).platform && to !== from;
    if (!fits || old.some((job) => job?.device_id !== from)) return refused(422, "move");
    const there = (path) =>
      folder && (path === folder.from || path.startsWith(`${folder.from}/`))
        ? folder.to + path.slice(folder.from.length)
        : path;
    const answered = { jobs: [], restores: [] };
    for (const job of old) {
      const id = (nextId += 1);
      const newest =
        restore && !job.image && runs.find((run) => run.job_id === job.id && run.restorable);
      const copied = { ...structuredClone(job), id, device_id: to, paths: job.paths.map(there) };
      // The disk it names is one of the old computer.
      if (job.image?.disk) copied.enabled = false;
      if (newest) {
        const order = restoreFrom(newest, { device_id: to }).body.id;
        const entry = going.find(({ command }) => command === order);
        const { done } = entry;
        copied.enabled = false;
        copied.held = "restoring";
        entry.done = () => {
          done();
          copied.enabled = job.enabled;
          delete copied.held;
        };
        answered.restores.push(order);
      }
      jobs.push(copied);
      answered.jobs.push(id);
    }
    return ok(answered);
  }

  function remove(ids) {
    const gone = [];
    const stay = [];
    for (const id of ids) {
      const run = runOf(id);
      if (!run?.restorable) continue;
      if (lockedUntil(run) !== null) stay.push({ id, reason: "locked" });
      else if (run.kept !== undefined) stay.push({ id, reason: "kept" });
      else if (going.some(({ snapshot }) => snapshot === id)) {
        stay.push({ id, reason: "restoring" });
      } else gone.push(id);
    }
    runs = runs.map((run) =>
      gone.includes(run.id)
        ? { ...run, restorable: false, stats: { ...run.stats, bytes_uploaded: 0 } }
        : run,
    );
    if (gone.length > 0) note("backups_deleted", null, gone.length);
    return ok({ deleted: gone, refused: stay });
  }

  const given = (deviceId) => user === null || user.devices.includes(deviceId);

  function overview() {
    const running = going
      .filter(({ what, run }) => what === "run" && given(run.device_id))
      .map(({ run }) => run);
    const all = [...running, ...runs.filter((run) => given(run.device_id))];
    const some = kept().filter((run) => given(run.device_id));
    return {
      snapshots: some.length,
      source_bytes: some.reduce((sum, run) => sum + run.stats.bytes, 0),
      stored_bytes: user ? null : stored(),
      free_bytes: user ? null : data.freeBeside(stored()),
      sweep_blocked: null,
      retention_held: false,
      alarms: user ? [] : open,
      concerns: user ? [] : concerns,
      waiting: [],
      running,
      latest: jobs.flatMap((job) => all.find((run) => run.job_id === job.id) ?? []).map(listed),
      history: all
        .filter((run) => run.started_at >= clock() - 31 * 86_400)
        .map((run) => ({ ...listed(run), files_skipped: run.stats.files_skipped })),
    };
  }

  /** Why this is not for the member who asks, or `undefined`. What is not theirs is not there. */
  function closed(route, id, query, body) {
    if (!OPEN_TO_MEMBERS.includes(route)) return refused(403, "admin_only");
    const run = (one) => runOf(one) ?? going.find((entry) => entry.run?.id === one)?.run;
    const foreign = (one) => one !== undefined && !given(run(one)?.device_id);
    if (route.includes("/devices/#") && !given(id)) return NOT_FOUND;
    if (/ \/(runs|snapshots)\/#/.test(route) && foreign(id)) return NOT_FOUND;
    if (query.has("since") && foreign(Number(query.get("since")))) return NOT_FOUND;
    if (/ \/(restores|commands)\/#/.test(route) && ordered.get(id) !== user.id) return NOT_FOUND;
    return route === "POST /snapshots/#/restore" ? closedTarget(runOf(id), body) : undefined;
  }
  /** A member writes only on the computer the backup is from: to where a file was, or into what its
   * jobs back up. */
  function closedTarget(run, { device_id: to, target, existing }) {
    const device = deviceOf(to ?? run.device_id);
    if (!device || !given(device.id)) return NOT_FOUND;
    if (device.id !== run.device_id) return refused(422, "target");
    if (!device.can_no_links) return refused(409, "unsupported");
    if (target.type === "original") return undefined;
    const allowed = jobs
      .filter((job) => job.device_id === device.id && !job.image)
      .flatMap(({ paths }) => paths)
      .some((path) => target.path === path || target.path.startsWith(`${path}/`));
    return allowed && existing !== "overwrite" ? undefined : refused(422, "target");
  }

  /** `undefined` when the settings of a member are fine. */
  function wrongMember({ name, devices: shared }, id) {
    const same = (one) => one.toLowerCase() === name.trim().toLowerCase();
    const known = shared.every((one) => deviceOf(one));
    if (!name.trim() || name.length > 40 || same("admin") || !known) return refused(422, "member");
    return members.some((one) => one.id !== id && same(one.name))
      ? refused(409, "name")
      : undefined;
  }
  function invite(member) {
    Object.assign(member, { state: "invited", invited_until: clock() + INVITED_FOR });
    factors.set(member.id, { ...NO_FACTOR });
    member.code = `demo-${String(member.id)}-${String((nextId += 1))}`;
    return ok({ code: member.code, expires_at: member.invited_until });
  }

  /** Whether there is an ordinary file at `path`, and how large it is. */
  function sizeIn(run, path) {
    if (!run?.restorable || run.image || !data.isFileOf(run, path)) return null;
    const folder = data.snapshotFolder(run, path.slice(0, path.lastIndexOf("/")));
    return folder?.entries.find((entry) => entry.path === path)?.size ?? 0;
  }
  /** What the files of a folder take, or `null` for one that is not there or is a whole backup. */
  function sizeOfFolder(run, path) {
    if (!run?.restorable || run.image || !path) return null;
    const entries = data.snapshotFolder(run, path)?.entries;
    // A folder nobody described further has something in it all the same.
    const known = data
      .snapshotFolder(run, path.slice(0, path.lastIndexOf("/")))
      ?.entries.some((entry) => entry.path === path && entry.type === "directory");
    if (!entries && !known) return null;
    return (entries ?? []).reduce((sum, { size }) => sum + (size ?? 0), 0) || 84 * MB;
  }
  const isOpen = (share) =>
    share.guesses < SHARE_GUESSES &&
    share.expires_ms > clock() * 1000 &&
    share.downloads < (share.max_downloads ?? Infinity) &&
    runOf(share.snapshot_id)?.restorable;
  const shareOf = (token) => shares.find((share) => share.token === token && isOpen(share));
  function shareFile(run, { path, valid_hours: hours, max_downloads: most, password }) {
    const file = sizeIn(run, path);
    const size = file ?? sizeOfFolder(run, path);
    if (size === null) return NOT_FOUND;
    if (shares.filter(isOpen).length >= 100) return refused(409, "too_many_shares");
    const made = {
      id: (nextId += 1),
      token: `demo-share-${String(nextId)}`,
      expires_ms: (clock() + hours * 3600) * 1000,
    };
    shares.unshift({
      ...made,
      snapshot_id: run.id,
      device_name: run.device_name,
      job_name: run.job_name,
      path,
      size,
      folder: file === null,
      password: password ?? null,
      guesses: 0,
      created_ms: clock() * 1000,
      downloads: 0,
      max_downloads: most,
    });
    note("share_created", run.device_name);
    return ok(made);
  }

  if (live) {
    // A third of it is done already.
    const entry = backUp(jobs[0], "full");
    const before = Math.round(runSeconds / 3);
    entry.from -= before;
    entry.until -= before;
    entry.run.started_at -= before;
  }

  function answer(method, address, body) {
    if (method !== "HEAD") return reply(method, address, body);
    if (!DOWNLOADS.test(address.pathname)) return undefined;
    const { status, body: refusal } = reply("GET", address, body);
    return { status, body: null, headers: status < 400 ? {} : { "x-error-code": refusal.code } };
  }

  function reply(method, address, body) {
    settle();
    for (const entry of going) entry.progress?.();
    const { pathname, searchParams: query } = address;
    const path = pathname.replace(/^.*\/api\/v1/, "");
    const id = Number(/\/(\d+)/.exec(path)?.[1]);
    const route = `${method} ${path.replace(/\/\d+/g, "/#")}`;
    const [days, offset] = [Number(query.get("days")), Number(query.get("offset_minutes"))];
    // Whoever has a link needs no account.
    if (path === "/share" || path === "/share/download") {
      const shared = shareOf(body?.token);
      if (!shared) return refused(404, "share_gone");
      if (shared.password !== null && body.password !== shared.password) {
        // Asking without one is no guess.
        if (body.password) shared.guesses += 1;
        return isOpen(shared) ? refused(403, "share_password") : refused(404, "share_gone");
      }
      if (path === "/share/download") {
        shared.downloads += 1;
        record("guest", "share_used", shared.device_name, null, null);
        return { ...ok(), file: shared.folder ? DEMO_ZIP : DEMO_FILE };
      }
      return ok({
        folder: shared.folder,
        name: shared.path.slice(shared.path.lastIndexOf("/") + 1),
        size: shared.size,
        expires_ms: shared.expires_ms,
        downloads_left:
          shared.max_downloads === null ? null : shared.max_downloads - shared.downloads,
      });
    }
    if (path === "/passkeys/challenge") {
      return host === null ? refused(409, "address") : ok({ challenge: CHALLENGE, host });
    }
    if (path === "/passkeys/login") {
      const used = passkeys.at(-1);
      if (!used) return refused(403, "passkey");
      used.last_used_at = clock();
      user = members.find((one) => one.id === used.owner) ?? null;
      signedIn = true;
      return ok({ secret: SECRET });
    }
    if (user) {
      const refusal = closed(route, id, query, body);
      if (refusal) return refusal;
    }
    if (method === "GET" && path.startsWith("/exports/")) {
      return exported.delete(path.slice("/exports/".length))
        ? { ...ok(), file: DEMO_EXPORT }
        : NOT_FOUND;
    }
    const member = path.startsWith("/members/") && members.find((one) => one.id === id);
    if (member === undefined) return NOT_FOUND;
    switch (route) {
      case "GET /session":
        return ok({
          state: signedIn ? "signed_in" : "signed_out",
          server_version: signedIn ? version : null,
          recovery_key_saved: keySaved,
          role: signedIn ? (user ? "member" : "admin") : null,
          name: signedIn ? (user?.name ?? null) : null,
          has_members: members.length > 0,
        });
      case "POST /login": {
        const name = (body.name ?? "").trim().toLowerCase();
        const who = members.find((one) => one.name.toLowerCase() === name);
        if (name !== "" && name !== "admin" && who?.state !== "active") {
          return refused(401, "wrong_password");
        }
        user = who ?? null;
        if (codeMissing(body)) return codeMissing(body);
        signedIn = true;
        if (who) who.last_seen_at = clock();
        note("signed_in");
        return ok({ secret: SECRET });
      }
      case "POST /join": {
        const invited = members.find((one) => one.code === body.code);
        if (!invited || invited.invited_until <= clock()) return refused(403, "invite");
        if ([...body.password].length < 10) return refused(422, "password_length");
        delete invited.code;
        Object.assign(invited, { state: "active", invited_until: null, last_seen_at: clock() });
        user = invited;
        signedIn = true;
        note("signed_in");
        return ok({ secret: SECRET });
      }
      case "POST /tickets":
        return ok({ ticket: `demo-${String((nextId += 1))}` });
      case "POST /logout":
        signedIn = false;
        user = null;
        return ok();
      case "POST /password":
        if (codeMissing(body)) return codeMissing(body);
        note("password_changed");
        return ok();

      case "GET /members":
        return ok(members.map((one) => ({ ...withFactor(one), code: undefined })));
      case "POST /members": {
        const wrong = wrongMember(body, null) ?? notShown(body);
        if (wrong) return wrong;
        const added = {
          id: (nextId += 1),
          ...settingsOf(body),
          second_factor: false,
          last_seen_at: null,
        };
        members = [...members, added];
        note("member_added", body.name);
        return invite(added);
      }
      case "PUT /members/#": {
        const more = body.devices.some((one) => !member.devices.includes(one));
        const wrong = wrongMember(body, id) ?? (more ? notShown(body) : undefined);
        if (wrong) return wrong;
        Object.assign(member, settingsOf(body));
        note("member_changed", member.name);
        return ok();
      }
      case "DELETE /members/#":
        members = members.filter((one) => one !== member);
        note("member_removed", member.name);
        return ok();
      case "POST /members/#/invite":
        if (notShown(body)) return notShown(body);
        note("member_invited", member.name);
        return invite(member);
      case "PUT /members/#/locked":
        if (!body.locked && member.state === "locked" && notShown(body)) return notShown(body);
        member.state = body.locked ? "locked" : "active";
        note(body.locked ? "member_locked" : "member_unlocked", member.name);
        return ok();
      case "POST /members/#/second-factor/disable":
        if (notShown(body)) return notShown(body);
        factors.set(id, { ...NO_FACTOR });
        note("second_factor_off", member.name);
        return ok();
      case "GET /activity": {
        const before = query.get("before");
        return ok(
          deeds
            .filter((one) => before === null || one.id < Number(before))
            .slice(0, Number(query.get("limit") ?? 50)),
        );
      }

      case "GET /lock":
        return ok({
          ...lock,
          locked: runs.filter((run) => lockedUntil(run) !== null).length,
        });
      case "PUT /lock": {
        const wanted = body.days;
        if (wanted !== null && (wanted < 1 || wanted > 365)) return refused(422, "lock");
        if (lock.days === null || (wanted !== null && wanted >= lock.days)) {
          if (wanted !== lock.days) {
            if (notShown(body)) return notShown(body);
            note("lock_raised");
          }
          Object.assign(lock, { days: wanted, lowering: null });
        } else {
          lock.lowering = { days: wanted, from: clock() + lock.days * 86_400 };
          note("lock_lowering");
        }
        return ok({ ...lock, locked: runs.filter((run) => lockedUntil(run) !== null).length });
      }
      case "DELETE /lock/lowering":
        lock.lowering = null;
        note("lock_lowering_withdrawn");
        return ok();
      case "POST /recovery-key/saved":
        keySaved = true;
        return ok();
      case "POST /retention/resume":
        note("retention_resumed");
        return ok();
      case "POST /recovery-key":
        if (codeMissing(body)) return codeMissing(body);
        return ok({ key: RECOVERY_KEY });

      case "GET /devices":
        return ok(
          devices
            .filter(({ id: one }) => given(one))
            .map((device) => ({
              ...device,
              // How full the store is, and what is to be updated, is the admin's.
              ...(user && { update: undefined }),
              quota: user
                ? undefined
                : {
                    ...device.quota,
                    used_bytes: usedBy(device.id),
                    measured_ms: (clock() - 20 * 60) * 1000,
                  },
            })),
        );
      case "PUT /devices/#/pause":
        pause(deviceOf(id), body.minutes);
        return ok();
      case "DELETE /devices/#/pause":
        goOn(deviceOf(id));
        return ok();
      case "PUT /devices/#/wake":
        deviceOf(id).wake = body.wake;
        return ok();
      case "PUT /devices/#/look": {
        const { group } = body;
        if (group !== null && (group.trim() !== group || group === "" || [...group].length > 40)) {
          return refused(422, "name");
        }
        deviceOf(id).look = body;
        return ok();
      }
      case "PUT /devices/#/quota":
        if (body.bytes !== null && body.bytes < 2 ** 30) return refused(422, "quota");
        deviceOf(id).quota.bytes = body.bytes;
        return ok();
      case "POST /devices/#/update":
        return deviceOf(id).update ? updateAgent(deviceOf(id)) : refused(409, "no_update");
      case "PATCH /devices/#":
        deviceOf(id).name = body.name;
        return ok();
      case "DELETE /devices/#/access":
        for (const job of jobs) if (job.device_id === id) job.enabled = false;
        Object.assign(deviceOf(id), { detached: true, online: false });
        going = going.filter((one) => one.run?.device_id !== id);
        note("device_detached", deviceOf(id).name);
        return ok();
      case "DELETE /devices/#": {
        const held = heldByLock(runs.filter((run) => run.device_id === id));
        if (held) return held;
        note("device_deleted", deviceOf(id).name);
        for (const job of jobs.filter((one) => one.device_id === id)) {
          jobs.splice(jobs.indexOf(job), 1);
        }
        runs = runs.filter((run) => run.device_id !== id);
        devices.splice(devices.indexOf(deviceOf(id)), 1);
        return ok();
      }
      case "PUT /devices/#/limits":
        deviceOf(id).limits = body;
        return ok();
      case "POST /devices/#/hooks":
        return ok(HOOKS[deviceOf(id).platform]);
      case "POST /devices/#/browse":
        if (!deviceOf(id).online) return refused(504, "silent");
        return data.browse(id, body.path)
          ? ok(data.browse(id, body.path))
          : refused(409, "not_listed");
      case "POST /devices/#/measure":
        if (!deviceOf(id).online) return refused(504, "silent");
        return ok(measure(body, { bytesPerSecond: 11.4 * MB }));
      case "POST /devices/#/cover": {
        if (!deviceOf(id).online) return refused(504, "silent");
        const own = jobs.filter((job) => job.device_id === id && !job.image);
        return ok(cover(body.path, runs, own));
      }
      case "POST /devices/#/disks":
        if (!deviceOf(id).online) return refused(504, "silent");
        return ok({ disks: data.DISKS[id] ?? [] });
      case "POST /devices/#/rescue":
        if (!runs.some((run) => run.device_id === id && run.image && run.restorable)) {
          return refused(409, "no_backup");
        }
        if (codeMissing(body)) return codeMissing(body);
        note("rescue_code", deviceOf(id).name);
        return ok({
          code: "DEM0-C0DE-DEM0-C0DE-DEM0-C0DE-DEM0-C0DE",
          expires_ms: (clock() + 3_600) * 1000,
        });
      case "DELETE /devices/#/rescue":
        note("rescue_ended", deviceOf(id).name);
        return ok();
      case "GET /devices/#/versions":
        return ok(data.versionsOf(runs, id, query.get("path") ?? ""));
      case "GET /devices/#/search":
        return ok(data.searchDevice(runs, id, query.get("q"), query.get("cursor")));
      case "POST /devices/#/move": {
        // The same request again gets the same answer and makes nothing twice.
        const answered = moves.get(body.request_id) ?? move(id, body);
        moves.set(body.request_id, answered);
        return answered;
      }
      case "GET /devices/#/suggestions":
        return seen.has(id) ? ok(places(id)) : refused(404, "never");
      case "POST /devices/#/suggestions":
        if (!deviceOf(id).online) return refused(504, "silent");
        seen.set(id, clock() * 1000);
        return ok(places(id));
      case "PUT /devices/#/suggestions/hidden":
        hidden.set(id, [
          ...(hidden.get(id) ?? []).filter((path) => !(body.show ?? []).includes(path)),
          ...(body.hide ?? []),
        ]);
        return ok();
      case "POST /enrollments":
        note("device_invited");
        if (newcomer && devices.length === 0) devices.push(newcomer);
        return ok(data.enrollment(clock()));
      case "GET /downloads":
        return ok(data.downloads);

      case "GET /jobs":
        return ok(jobs.filter((job) => given(job.device_id)));
      case "POST /devices/#/jobs": {
        const job = { ...body, id: (nextId += 1), device_id: id };
        jobs.push(job);
        return ok(job);
      }
      case "PUT /jobs/#": {
        const job = jobOf(id);
        const shorter = keepsFewer(job.retention, body.retention);
        if (shorter && notShown(body)) return notShown(body);
        if (shorter) note("retention_shortened", job.name);
        if (job.enabled && !body.enabled) note("job_off", job.name);
        if (coversLess(job, body)) note("job_narrowed", job.name);
        jobs.splice(jobs.indexOf(job), 1, { ...settingsOf(body), id, device_id: job.device_id });
        return ok();
      }
      case "DELETE /jobs/#": {
        const held = heldByLock(runs.filter((run) => run.job_id === id));
        if (held) return held;
        note("job_deleted", jobOf(id).name);
        jobs.splice(jobs.indexOf(jobOf(id)), 1);
        runs = runs.filter((run) => run.job_id !== id);
        return ok();
      }
      case "GET /jobs/#/large": {
        const newest = runs.find((run) => run.job_id === id && run.restorable);
        return newest ? found(data.large(newest, query.get("path"))) : refused(409, "no_backup");
      }
      case "POST /jobs/#/run": {
        if (jobOf(id).held === "restoring") return refused(409, "restoring_files");
        const device = deviceOf(jobOf(id).device_id);
        if (device.pause) return refused(409, "paused");
        if (device.quota.bytes !== null && usedBy(device.id) >= device.quota.bytes) {
          return refused(409, "quota");
        }
        const entry = backUp(jobOf(id), body.kind);
        entry.command = nextId += 1;
        commands.set(entry.command, null);
        return ok({ id: entry.command, result: null });
      }
      case "POST /jobs/#/trial":
        return tryRestore(jobOf(id));
      case "GET /trials":
        return ok(trials);
      case "PUT /trials":
        if (body.every_days !== trials.settings.every_days)
          note(body.every_days === null ? "trials_off" : "trials_changed");
        trials.settings = body;
        return ok();
      case "GET /commands/#":
        return commands.has(id) ? ok({ id, result: commands.get(id) }) : NOT_FOUND;
      case "POST /commands/#/cancel":
      case "POST /runs/#/cancel":
        for (const one of going.filter((one) => one.run?.id === id || one.command === id)) {
          one.stop?.();
          commands.set(one.command, { result: "cancelled" });
          going.splice(going.indexOf(one), 1);
        }
        return ok();

      case "GET /overview":
        return ok(overview());
      case "GET /statistics":
        return ok(data.statistics(runs, clock(), days, offset));
      case "GET /statistics/storage":
        return ok(data.storage(runs, jobs, clock(), days, offset));
      case "POST /concerns/#/dismiss":
        concerns = concerns.filter((concern) => concern.id !== id);
        return ok();
      case "GET /drill":
        return ok(drillStatus());
      case "PUT /drill":
        drill.every_days = body.every_days;
        return ok(drillStatus());
      case "POST /drill/steps": {
        if (body.step === "key") return refused(422, "bad_request");
        const there = {
          copy: copy.settings.target !== null && copy.complete_at !== null && !copy.error,
          restore: trials.jobs.some(({ message }) => message === null),
        };
        return body.skipped || (there[body.step] ?? true)
          ? drillStep(body.step, body.skipped)
          : refused(409, "drill");
      }
      case "POST /drill/key": {
        const plain = (key) => key.replace(/[^0-9a-z]/gi, "").toUpperCase();
        return plain(body.recovery_key) === plain(RECOVERY_KEY)
          ? drillStep("key")
          : refused(403, "wrong_key");
      }
      case "GET /server-update":
        return ok(news);
      case "PUT /server-update":
        Object.assign(news, {
          looks: body.looks,
          checked_at: body.looks ? clock() : null,
          ...newerParts(body.looks),
        });
        return ok(news);
      case "POST /alarms/#/dismiss":
        open = open.filter((alarm) => alarm.id !== id);
        return ok();

      case "GET /runs": {
        const [job, before] = [query.get("job_id"), query.get("before")];
        const [device, result] = [query.get("device_id"), query.get("result")];
        if (![null, "trouble", "complete"].includes(result)) return refused(400, "invalid");
        return ok(
          [...going.flatMap(({ run }) => run ?? []), ...runs]
            .filter((run) => given(run.device_id))
            .filter((run) => job === null || run.job_id === Number(job))
            .filter((run) => device === null || run.device_id === Number(device))
            .filter((run) => result === null || resultOf(run) === result)
            .filter((run) => before === null || run.id < Number(before))
            .slice(0, Number(query.get("limit")))
            .map(listed),
        );
      }
      case "GET /runs/#": {
        const run = runOf(id) ?? going.find((one) => one.run?.id === id)?.run;
        const { message, reason, warnings } = run ?? {};
        return run ? ok({ ...listed(run), message, reason, warnings }) : NOT_FOUND;
      }
      case "GET /snapshots/#/image/partitions":
        return runOf(id)?.image
          ? ok({ partitions: data.IMAGE_PARTITIONS })
          : refused(409, "not_image");
      case "GET /snapshots/#/image/entries":
        return fromImage(id, query, ({ folder }) => {
          const part = folder && data.imageFolder(runOf(id), folder, query.get("cursor"));
          return part ? ok(part) : folder ? refused(422, "query") : NOT_FOUND;
        });
      case "GET /snapshots/#/image/file":
        return fromImage(id, query, ({ file }) =>
          file ? { ...ok(), file: DEMO_FILE } : NOT_FOUND,
        );
      case "GET /snapshots/#/image/zip":
        return fromImage(id, query, ({ folder }) =>
          folder ? { ...ok(), file: DEMO_ZIP } : NOT_FOUND,
        );
      case "GET /snapshots/#/entries":
        if (runOf(id)?.image) return refused(409, "image");
        return found(runOf(id) && data.snapshotFolder(runOf(id), query.get("path")));
      case "GET /snapshots/#/file":
      case "GET /snapshots/#/zip": {
        const run = runOf(id);
        if (!run) return NOT_FOUND;
        if (run.image) return refused(409, "content");
        const isFile = path.endsWith("/file");
        const there = isFile
          ? data.isFileOf(run, query.get("path"))
          : data.snapshotFolder(run, query.get("path"));
        return there ? { ...ok(), file: isFile ? DEMO_FILE : DEMO_ZIP } : NOT_FOUND;
      }
      case "GET /snapshots/#/search":
        return found(
          runOf(id) && data.searchSnapshot(runOf(id), query.get("q"), query.get("path")),
        );
      case "GET /snapshots/#/changes": {
        const older = runOf(Number(query.get("since")));
        const changes =
          runOf(id) && data.changesOf(runOf(id), older, made.alarm, query.get("cursor"));
        return changes ? ok(changes) : refused(422, "snapshots");
      }
      case "GET /snapshots/#/preview": {
        const file = data.previewOf(query.get("path"), runOf(id));
        return file ? { status: 200, body: null, file } : refused(415, "no_preview");
      }
      case "POST /snapshots/#/exports": {
        const run = runOf(id);
        if (!run?.restorable) return NOT_FOUND;
        if (run.image) return refused(409, "image");
        if (body.path !== null && sizeOfFolder(run, body.path) === null) return NOT_FOUND;
        const name = body.path?.slice(body.path.lastIndexOf("/") + 1) || run.job_name;
        const ticket = `demo-export-${String((nextId += 1))}`;
        exported.add(ticket);
        return ok({ ticket, name: `${name}.hbexport` });
      }
      case "POST /snapshots/#/shares":
        return shareFile(runOf(id), body);
      case "GET /shares":
        return ok(
          shares.filter(isOpen).map((one) => ({
            ...one,
            has_password: one.password !== null,
            token: undefined,
            password: undefined,
            guesses: undefined,
          })),
        );
      case "DELETE /shares/#": {
        const ended = shares.find((one) => one.id === id && isOpen(one));
        if (!ended) return NOT_FOUND;
        shares = shares.filter((one) => one !== ended);
        note("share_ended", ended.device_name);
        return ok();
      }
      case "POST /snapshots/delete":
        return remove(body.ids);
      case "PUT /snapshots/#/keep":
        runOf(id).kept = body.label;
        return ok();
      case "DELETE /snapshots/#/keep":
        delete runOf(id).kept;
        return ok();
      case "POST /snapshots/#/restore":
        return restoreFrom(runOf(id), body);
      case "POST /snapshots/#/restore-image":
        return restoreImage(runOf(id), body);
      case "GET /restores":
        return ok(restores.filter((one) => user === null || ordered.get(one.id) === user.id));
      case "GET /restores/#":
        return found(restores.find((restore) => restore.id === id));

      case "GET /notices":
        return ok(notices);
      case "PUT /notices":
        if ((goesElsewhere(body) || tellsLess(body)) && notShown(body)) return notShown(body);
        // As the server does: a stored secret is never handed out again.
        notices = { ...settingsOf(body), channels: body.channels.map(withoutSecret) };
        return ok();
      case "POST /notices/test":
        if (goesElsewhere(body) && notShown(body)) return notShown(body);
        return ok({ errors: body.channels.map(() => null) });
      case "POST /notices/weekly/test":
        return ok({ errors: notices.channels.map(() => null) });
      case "GET /check":
        return ok({ ...check, running: progress("check") });
      case "PUT /check":
        check.settings = body;
        return ok();
      case "POST /check/start":
        if (active("check")) return refused(409, "running");
        begin("check", {
          done: () => {
            check.last = {
              ...check.last,
              started_at: clock() - TAKES.check,
              finished_at: clock(),
              bytes: Math.round(stored() * 0.97),
            };
          },
        });
        return ok();
      case "GET /copy":
        return ok({ ...copy, running: progress("copy"), looking: false });
      case "PUT /copy":
        {
          const { target, keep_deleted_days: before } = copy.settings;
          const elsewhere = target !== null && placeOf(target) !== placeOf(body.target);
          const shorter = target !== null && body.keep_deleted_days < before;
          const changed = inOrder(target) !== inOrder(body.target);
          if ((changed || body.keep_deleted_days !== before) && notShown(body)) {
            return notShown(body);
          }
          copy.lowering = shorter ? { days: before, from: clock() + before * 86_400 } : null;
          note(elsewhere || shorter ? "copy_weakened" : "copy_changed");
        }
        copy.settings = settingsOf(body);
        return ok();
      // Copying begins by itself once the place is prepared.
      case "POST /copy/prepare":
      case "POST /copy/start":
        if (active("copy")) return refused(409, "running");
        copy.error = null;
        begin("copy", {
          done: () => {
            Object.assign(copy, { complete_at: clock(), snapshots: kept().length });
          },
        });
        return ok();
      case "GET /passkeys":
        return ok({ host, keys: ownPasskeys().map(asPasskey) });
      case "POST /passkeys/begin":
        if (host === null) return refused(409, "address");
        if (notShown(body)) return notShown(body);
        return ok({
          challenge: CHALLENGE,
          host,
          user_handle: "ZGVtbw",
          user_name: user?.name ?? "admin",
          exclude: [],
        });
      case "POST /passkeys": {
        const made = {
          id: (nextId += 1),
          owner: user?.id ?? null,
          name: body.name,
          created_at: clock(),
          last_used_at: null,
        };
        passkeys.push(made);
        return ok(asPasskey(made));
      }
      case "DELETE /passkeys/#": {
        const gone = ownPasskeys().find((one) => one.id === id);
        if (!gone) return NOT_FOUND;
        passkeys = passkeys.filter((one) => one !== gone);
        return ok();
      }
      case "GET /second-factor":
        return ok(factor());
      case "POST /second-factor/begin":
        return ok({
          secret: "JBSWY3DPEHPK3PXP",
          uri: "otpauth://totp/Hangar%20Backup:demo?secret=JBSWY3DPEHPK3PXP&issuer=Hangar%20Backup",
        });
      case "POST /second-factor/confirm":
        if (!/^\d{6}$/.test(body.code)) return refused(401, "code");
        note("second_factor_on");
        passkeys = passkeys.filter(({ owner }) => owner !== (user?.id ?? null));
        Object.assign(factor(), { enabled: true, recovery_codes_left: CODES.length });
        return ok({ codes: CODES });
      case "POST /second-factor/disable":
        Object.assign(factor(), NO_FACTOR);
        note("second_factor_off");
        return ok();
      default:
        return undefined;
    }
  }

  // What somebody looking at the demo finds beside the calm days.
  if (alarms) {
    const [office, laptop, studio, server] = devices;
    for (const device of [office, laptop, server]) {
      device.agent_version = "0.1.0";
      device.update = { version, order: null };
    }
    laptop.wake = true;
    laptop.update.order = {
      state: "failed",
      at_ms: (clock() - 26 * 3_600) * 1000,
      reason: { code: "update_taken_back" },
    };
    // Its program is from before members could restore.
    delete laptop.can_no_links;
    server.quota.bytes = Math.ceil(usedBy(server.id) / 0.86 / GB) * GB;
    const failed = runs.find((run) => run.device_id === laptop.id && run.state === "failed");
    if (failed) {
      failed.message = "the backups of the computer were paused";
      failed.reason = { code: "paused" };
    }
    // A backup runs on the MacBook, and somebody paused it a while ago for an hour.
    const entry = backUp(
      jobs.find((job) => job.device_id === studio.id),
      "incremental",
    );
    entry.command = nextId += 1;
    entry.from -= 25 * 60 + 5;
    entry.until -= 25 * 60 + 5;
    entry.run.started_at = entry.from;
    entry.run.trigger = "schedule";
    pause(studio, 60, "device", clock() - 25 * 60);
    entry.heldAt = clock() - 25 * 60;
  }

  return { answer, opened };
}
