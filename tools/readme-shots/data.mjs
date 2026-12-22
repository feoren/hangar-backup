// The example data of the README screenshots, as the server sends it (docs/http-api.md): four
// invented computers with ten weeks of backups. Everything follows from the fixed clock and a fixed
// seed, so the same data comes out on every run. No real names, computers, paths or addresses.

const MINUTE = 60;
const DAY = 86_400;
const MB = 1e6;
const GB = 1e9;

/** Thursday, 17 December 2026, 14:05 UTC: "now" for the pages and for the server. */
export const NOW = Date.UTC(2026, 11, 17, 14, 5) / 1000;
const TODAY = Math.floor(NOW / DAY);
/** Backups started that many days ago. */
const DAYS = 75;

const AGENT = {
  agent_version: "0.1.0",
  enrolled_at: NOW - DAYS * DAY,
  can_keep_both: true,
  can_image: true,
};

export const devices = [
  {
    ...AGENT,
    id: 1,
    name: "Office PC",
    platform: "windows",
    os_version: "Windows 11 Pro",
    last_seen_at: NOW - 4,
    online: true,
  },
  {
    ...AGENT,
    id: 2,
    name: "Family laptop",
    platform: "windows",
    os_version: "Windows 11 Home",
    last_seen_at: NOW - 130 * MINUTE,
    online: false,
  },
  {
    ...AGENT,
    id: 3,
    name: "MacBook Air",
    platform: "macos",
    os_version: "macOS 26.1",
    last_seen_at: NOW - 7,
    online: true,
  },
  {
    ...AGENT,
    id: 4,
    name: "Home server",
    platform: "linux",
    os_version: "Debian GNU/Linux 13 (trixie)",
    last_seen_at: NOW - 2,
    online: true,
  },
];

/**
 * The jobs, each with what its backups look like: `files` and `size` of the source, `news` the
 * least and the most new data of a day, `missed` the share of days the computer was off, `ends`
 * other results than a complete backup, by how many days ago.
 */
const PLANS = [
  {
    job: job(1, 1, "Documents", ["D:/Office"], 12 * 60),
    source: {
      files: 31_480,
      size: 48.6 * GB,
      news: [90 * MB, 620 * MB],
      missed: 0.04,
    },
    ends: { 17: "warnings" },
  },
  {
    job: job(2, 1, "Photos", ["D:/Photos"], 20 * 60),
    source: {
      files: 24_915,
      size: 212 * GB,
      news: [0, 900 * MB],
      missed: 0.05,
    },
    ends: {},
  },
  {
    job: job(3, 2, "Family files", ["D:/Family"], 19 * 60),
    source: {
      files: 18_260,
      size: 64.3 * GB,
      news: [60 * MB, 480 * MB],
      missed: 0.24,
    },
    ends: { 1: "warnings", 9: "failed" },
  },
  {
    job: job(4, 3, "Projects", ["/Users/studio"], 13 * 60),
    source: {
      files: 87_340,
      size: 22.7 * GB,
      news: [150 * MB, 1.1 * GB],
      missed: 0.1,
    },
    ends: { 24: "failed" },
  },
  {
    job: job(5, 4, "Websites", ["/srv/www"], 3 * 60),
    source: {
      files: 52_106,
      size: 9.4 * GB,
      news: [20 * MB, 160 * MB],
      missed: 0,
    },
    ends: {},
  },
];

/** A job as a new one starts: every day only what changed, on Sunday everything. */
function job(id, deviceId, name, paths, minute) {
  return {
    id,
    device_id: deviceId,
    name,
    paths,
    excludes: [],
    enabled: true,
    method: "incremental",
    schedules: [
      { kind: "incremental", weekdays: [0, 1, 2, 3, 4, 5], minute },
      { kind: "full", weekdays: [6], minute },
    ],
    retention: { keep_last: 10, keep_days: 90 },
  };
}

export const jobs = PLANS.map((plan) => plan.job);

/** Numbers from 0 to 1 that look random and are the same every time (mulberry32). */
function dice(seed) {
  let state = seed;
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
    mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
    return ((mixed ^ (mixed >>> 14)) >>> 0) / 2 ** 32;
  };
}

const LOCKED = "The file is in use by another program.";

function backUp({ job, source, ends }, daysAgo, roll) {
  const startedAt = (TODAY - daysAgo) * DAY + job.schedules[0].minute * MINUTE;
  const state = ends[daysAgo] ?? "succeeded";
  // The first of January 1970 was a Thursday; 6 is Sunday, as in a schedule.
  const weekday = (TODAY - daysAgo + 3) % 7;
  const kind = weekday === 6 || daysAgo === DAYS ? "full" : "incremental";
  const failed = state === "failed";
  // The sources grew over the weeks; a failed run got only a part of the way.
  const part = (1 - daysAgo * 0.0011) * (failed ? 0.18 : 1);
  const [least, most] = source.news;
  const size = Math.round(source.size * part);
  // Photos come in after a weekend away.
  const trip = job.id === 2 && weekday === 6 && roll() > 0.45 ? 3.2 * GB * (0.6 + roll()) : 0;
  const fresh = Math.round((least + (most - least) * roll() ** 2 + trip) * (failed ? 0.2 : 1));
  const uploaded = daysAgo === DAYS ? Math.round(size * 0.86) : fresh;
  const bytesRead = kind === "full" ? size : Math.min(size, Math.round(uploaded * 1.4));
  const skipped = state === "warnings" ? 2 : 0;
  const files = Math.round(source.files * part);
  return {
    job_id: job.id,
    job_name: job.name,
    device_id: job.device_id,
    device_name: devices.find(({ id }) => id === job.device_id).name,
    kind,
    state,
    started_at: startedAt,
    finished_at: startedAt + 25 + Math.round(bytesRead / (110 * MB) + files / 900),
    stats: {
      files,
      folders: Math.round(files / 14),
      bytes: size,
      files_read: kind === "full" ? files : Math.round(files * 0.006),
      bytes_read: bytesRead,
      bytes_uploaded: uploaded,
      files_skipped: skipped,
    },
    current_path: null,
    message: failed ? "The server could not be reached." : null,
    restorable: !failed,
    warnings:
      skipped === 0
        ? []
        : ["Mail/archive.pst", "Mail/calendar.pst"].map((name) => ({
            path: `${job.paths[0]}/${name}`,
            message: LOCKED,
          })),
  };
}

function backUpEverything() {
  const roll = dice(20_261_217);
  const made = [];
  for (let daysAgo = DAYS; daysAgo >= 0; daysAgo -= 1) {
    for (const plan of PLANS) {
      const due = (TODAY - daysAgo) * DAY + plan.job.schedules[0].minute * MINUTE;
      const missed = roll() < plan.source.missed;
      const fixed = daysAgo < 3 || daysAgo === DAYS || daysAgo in plan.ends;
      if (due < NOW && (fixed || !missed)) made.push(backUp(plan, daysAgo, roll));
    }
  }
  made.sort((one, other) => one.started_at - other.started_at);
  // Newest first, as the server lists them.
  return made.map((run, index) => ({ id: index + 1, ...run })).reverse();
}

/** Every backup with its warnings, newest first. */
export const runs = backUpEverything();

const latestOf = (jobId) => runs.find((run) => run.job_id === jobId);
const sum = (list, of) => list.reduce((total, one) => total + of(one), 0);
const kept = runs.filter((run) => run.restorable);

export const overview = {
  snapshots: kept.length,
  source_bytes: sum(kept, (run) => run.stats.bytes),
  // Compressed on the way in.
  stored_bytes: Math.round(sum(runs, (run) => run.stats.bytes_uploaded) * 0.91),
  free_bytes: 2.7e12,
  sweep_blocked: null,
  retention_held: false,
  waiting: [],
  running: [],
  latest: jobs.map((job) => latestOf(job.id)),
  history: runs.filter((run) => run.started_at >= (TODAY - 30) * DAY),
};

/** `GET /statistics`: what the runs of each day on each device did. */
export function statistics(days, offsetMinutes) {
  const dayOf = (seconds) => Math.floor((seconds + offsetMinutes * MINUTE) / DAY);
  const figures = new Map();
  for (const run of runs) {
    const day = dayOf(run.started_at);
    if (day <= dayOf(NOW) - days) continue;
    const key = `${day} ${run.device_id}`;
    const figure = figures.get(key) ?? {
      day,
      device_id: run.device_id,
      succeeded: 0,
      warnings: 0,
      failed: 0,
      bytes_uploaded: 0,
    };
    figure[run.state] += 1;
    figure.bytes_uploaded += run.stats.bytes_uploaded;
    figures.set(key, figure);
  }
  return [...figures.values()];
}

/** The backup the restore scene looks into. */
export const OPENED = latestOf(1).id;
export const OPENED_FOLDER = "D:/Office";

export const restores = [
  {
    id: 1,
    snapshot_id: runs.find((run) => run.job_id === 4 && run.started_at < NOW - DAY).id,
    job_name: "Projects",
    snapshot_at: runs.find((run) => run.job_id === 4 && run.started_at < NOW - DAY).started_at,
    device_name: "MacBook Air",
    ordered_at: NOW - 5 * 60 * MINUTE + 11 * MINUTE,
    state: "succeeded",
    kept: 0,
    progress: null,
  },
];

const folder = (name, modified) => ({
  name,
  type: "directory",
  size: null,
  modified,
});
const file = (name, size, modified) => ({ name, type: "file", size, modified });

/** The folders of the opened backup, by path; `""` is where it starts. */
const FOLDERS = {
  "": [{ ...folder("Office", "2026-12-17T10:48"), path: OPENED_FOLDER }],
  [OPENED_FOLDER]: [
    folder("Contracts", "2026-12-14T09:12"),
    folder("Invoices 2026", "2026-12-16T16:40"),
    folder("Meeting notes", "2026-12-17T10:48"),
    file("Budget 2027.xlsx", 184_320, "2026-12-17T09:31"),
    file("Floor plan.pdf", 2_410_000, "2026-11-03T14:18"),
    file("Project plan.docx", 96_250, "2026-12-16T15:55"),
  ],
};

/** `GET /snapshots/{id}/entries`; `null` for a folder that is not there. */
export function snapshotFolder(path) {
  const found = FOLDERS[path ?? ""];
  if (!found) return null;
  const entries = found.map(({ modified, ...entry }) => ({
    path: `${path}/${entry.name}`,
    ...entry,
    modified_ns: Date.parse(`${modified}:00Z`) * 1e6,
  }));
  return { entries, next: null };
}

/** What the folder picker sees on the Office PC. */
const DRIVES = {
  "": ["C:", "D:"],
  "D:": ["Music", "Office", "Photos", "Videos"],
};

/** `POST /devices/{id}/browse`; `null` for a folder that is not there. */
export function browse(path) {
  const found = DRIVES[path ?? ""];
  if (!found) return null;
  return {
    entries: found.map((name) => ({
      path: path ? `${path}/${name}` : name,
      name,
      is_folder: true,
      size: null,
    })),
    more: false,
  };
}

/** A server behind a proxy with a certificate of its own: no fingerprint, no pin. */
export const enrollment = {
  invite: "https://backup.example.org/invite#K7QM2XR9HT4WBN6P",
  expires_at: NOW + 60 * MINUTE,
};
export const downloads = {
  targets: ["windows-x86_64", "linux-x86_64", "macos-aarch64", "macos-x86_64"],
  pin: null,
};

/** What the icon beside the clock of the Office PC shows (`Shown` in tray/src/window.rs). */
export function trayState(texts) {
  const own = runs.filter((run) => run.device_id === 1).slice(0, 30);
  return {
    language: "en",
    texts: texts.en,
    status: "saved",
    statusText: "Everything is backed up",
    now: NOW,
    asked: [],
    note: null,
    journal: {
      can_start: true,
      jobs: jobs
        .filter((job) => job.device_id === 1)
        .map(({ id, name }) => ({
          id,
          name,
          active: true,
          running: false,
          waiting: false,
          last: latestOf(id).state,
        })),
      // Oldest first, as the agent keeps them.
      runs: own.reverse().map((run) => ({
        job: run.job_id,
        state: run.state,
        kind: run.kind,
        started: run.started_at,
        ended: run.finished_at,
        files: run.stats.files,
        files_skipped: run.stats.files_skipped,
        bytes_uploaded: run.stats.bytes_uploaded,
      })),
    },
  };
}
