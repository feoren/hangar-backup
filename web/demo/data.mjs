// The example data of the README screenshots and of the demo (web/demo), as the server sends it
// (docs/http-api.md): four invented computers with ten weeks of backups. Everything follows from
// the clock it is made for and a fixed seed, so the same data comes out on every run. No real
// names, computers, paths or addresses.

const MINUTE = 60;
const DAY = 86_400;
const MB = 1e6;
const GB = 1e9;

/** Thursday, 17 December 2026, 14:05 UTC: "now" for the screenshots. */
export const NOW = Date.UTC(2026, 11, 17, 14, 5) / 1000;
/** Backups started that many days ago. */
const DAYS = 75;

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

/** The folders of each job's backups, by path; `""` is where a backup starts. A time is written as
 * days before the backup and a time of day. */
const FOLDERS = {
  1: {
    "": [folder("Office", 0, "10:48", "D:/Office")],
    "D:/Office": [
      folder("Contracts", 3, "09:12"),
      folder("Invoices 2026", 1, "16:40"),
      folder("Meeting notes", 0, "10:48"),
      file("Budget 2027.xlsx", 184_320, 0, "09:31"),
      file("Floor plan.pdf", 2_410_000, 44, "14:18"),
      file("Project plan.docx", 96_250, 1, "15:55"),
    ],
    "D:/Office/Contracts": [
      file("Cleaning service.pdf", 318_000, 212, "11:02"),
      file("Lease.pdf", 1_240_000, 390, "10:15"),
      file("Phone and internet.pdf", 402_000, 3, "09:12"),
    ],
    "D:/Office/Invoices 2026": [
      file("2026-1041.pdf", 88_400, 9, "15:20"),
      file("2026-1042.pdf", 91_200, 6, "11:47"),
      file("2026-1043.pdf", 86_900, 1, "16:40"),
    ],
    "D:/Office/Meeting notes": [
      file("Kickoff.md", 6_300, 15, "10:05"),
      file("Weekly.md", 14_800, 0, "10:48"),
    ],
  },
  2: {
    "": [folder("Photos", 4, "18:22", "D:/Photos")],
    "D:/Photos": [
      folder("Autumn walk", 46, "17:30"),
      folder("Birthday", 19, "20:11"),
      folder("Lake weekend", 4, "18:22"),
    ],
    "D:/Photos/Autumn walk": [
      file("IMG_2204.jpg", 4_820_000, 46, "16:58"),
      file("IMG_2205.jpg", 5_140_000, 46, "17:30"),
    ],
    "D:/Photos/Birthday": [
      file("Cake.jpg", 3_960_000, 19, "19:40"),
      file("Everyone.jpg", 6_310_000, 19, "20:11"),
    ],
    "D:/Photos/Lake weekend": [
      file("Boat.jpg", 5_720_000, 4, "15:02"),
      file("Sunset.jpg", 4_410_000, 4, "18:22"),
    ],
  },
  3: {
    "": [folder("Family", 1, "18:05", "D:/Family")],
    "D:/Family": [
      folder("Recipes", 12, "12:40"),
      folder("School", 1, "18:05"),
      file("Address list.xlsx", 42_100, 30, "20:12"),
      file("Holiday plan.docx", 61_700, 2, "21:03"),
    ],
    "D:/Family/Recipes": [
      file("Apple pie.docx", 38_200, 12, "12:40"),
      file("Pumpkin soup.docx", 35_900, 51, "17:15"),
    ],
    "D:/Family/School": [file("Timetable.pdf", 120_400, 1, "18:05")],
  },
  4: {
    "": [folder("studio", 0, "12:20", "/Users/studio")],
    "/Users/studio": [
      folder("Brand refresh", 2, "17:12"),
      folder("Website", 0, "12:20"),
      file("Ideas.txt", 8_900, 0, "11:41"),
      file("Portfolio.pdf", 18_600_000, 33, "15:27"),
    ],
    "/Users/studio/Brand refresh": [
      file("Colors.ase", 12_400, 20, "10:33"),
      file("Logo.ai", 2_930_000, 2, "17:12"),
    ],
    "/Users/studio/Website": [
      file("Layout.fig", 9_870_000, 0, "12:20"),
      file("Texts.docx", 74_300, 1, "16:06"),
    ],
  },
  5: {
    "": [folder("www", 0, "02:10", "/srv/www")],
    "/srv/www": [folder("shop.example.org", 0, "02:10"), folder("www.example.org", 5, "14:44")],
    "/srv/www/shop.example.org": [
      file("config.php", 5_120, 61, "08:30"),
      file("database.sql.gz", 41_800_000, 0, "02:10"),
    ],
    "/srv/www/www.example.org": [
      file("index.html", 18_300, 5, "14:44"),
      file("robots.txt", 310, 190, "09:00"),
    ],
  },
};

function folder(name, daysBefore, time, path) {
  return { name, type: "directory", size: null, daysBefore, time, path };
}

function file(name, size, daysBefore, time) {
  return { name, type: "file", size, daysBefore, time };
}

/** What somebody looking at the demo finds beside the calm days: something to look into. */
const ALARM = { job: 4, changed: 14_210, removed: 3_020 };

/**
 * Everything the invented server knows. `now` is its clock, `offsetMinutes` how far the clock of
 * the reader is from UTC, so that backups are made at the same time of day everywhere.
 */
export function makeData({ now = NOW, offsetMinutes = 0, version = "0.2.0" } = {}) {
  const today = Math.floor((now + offsetMinutes * MINUTE) / DAY);
  const at = (daysAgo, minute) =>
    (today - daysAgo) * DAY + minute * MINUTE - offsetMinutes * MINUTE;

  const AGENT = {
    agent_version: version,
    enrolled_at: now - DAYS * DAY,
    can_keep_both: true,
    can_image: true,
    can_limit: true,
    can_hooks: true,
  };

  const devices = [
    {
      ...AGENT,
      id: 1,
      name: "Office PC",
      platform: "windows",
      os_version: "Windows 11 Pro",
      last_seen_at: now - 4,
      online: true,
    },
    {
      ...AGENT,
      id: 2,
      name: "Family laptop",
      platform: "windows",
      os_version: "Windows 11 Home",
      last_seen_at: now - 130 * MINUTE,
      online: false,
    },
    {
      ...AGENT,
      id: 3,
      name: "MacBook Air",
      platform: "macos",
      os_version: "macOS 26.1",
      last_seen_at: now - 7,
      online: true,
    },
    {
      ...AGENT,
      id: 4,
      name: "Home server",
      platform: "linux",
      os_version: "Debian GNU/Linux 13 (trixie)",
      last_seen_at: now - 2,
      online: true,
    },
  ];

  function backUp({ job, source, ends }, daysAgo, roll) {
    const startedAt = at(daysAgo, job.schedules[0].minute);
    const state = ends[daysAgo] ?? "succeeded";
    // The first of January 1970 was a Thursday; 6 is Sunday, as in a schedule.
    const weekday = (today - daysAgo + 3) % 7;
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
        const due = at(daysAgo, plan.job.schedules[0].minute);
        const missed = roll() < plan.source.missed;
        const fixed = daysAgo < 3 || daysAgo === DAYS || daysAgo in plan.ends;
        if (due < now && (fixed || !missed)) made.push(backUp(plan, daysAgo, roll));
      }
    }
    made.sort((one, other) => one.started_at - other.started_at);
    // Newest first, as the server lists them.
    return made.map((run, index) => ({ id: index + 1, ...run })).reverse();
  }

  // Every backup with its warnings, newest first.
  const runs = backUpEverything();
  const latestOf = (jobId) => runs.find((run) => run.job_id === jobId);
  const keep = runs.find(
    (run) => run.job_id === 1 && run.kind === "full" && run.started_at < now - 20 * DAY,
  );
  keep.kept = "Before the move";

  const source = runs.find((run) => run.job_id === 4 && run.started_at < now - DAY);
  const restores = [
    {
      id: 1,
      snapshot_id: source.id,
      job_name: source.job_name,
      snapshot_at: source.started_at,
      device_name: source.device_name,
      ordered_at: now - 5 * 60 * MINUTE + 11 * MINUTE,
      state: "succeeded",
      kept: 0,
      progress: null,
    },
  ];

  const changed = latestOf(ALARM.job);
  const alarm = {
    id: changed.id,
    job_id: changed.job_id,
    at: changed.started_at,
    changed: ALARM.changed,
    removed: ALARM.removed,
    total: changed.stats.files,
    before: runs.find((run) => run.job_id === ALARM.job && run.restorable && run.id < changed.id)
      .id,
  };

  return {
    devices,
    jobs: structuredClone(PLANS.map((plan) => plan.job)),
    runs,
    restores,
    alarm,
    /** The backup the restore scene looks into. */
    opened: latestOf(1).id,
  };
}

export const OPENED_FOLDER = "D:/Office";

/** `GET /statistics`: what the runs of each day on each device did. */
export function statistics(runs, now, days, offsetMinutes) {
  const dayOf = (seconds) => Math.floor((seconds + offsetMinutes * MINUTE) / DAY);
  const figures = new Map();
  for (const run of runs) {
    const day = dayOf(run.started_at);
    if (day <= dayOf(now) - days) continue;
    const key = `${day} ${run.device_id}`;
    const figure = figures.get(key) ?? {
      day,
      device_id: run.device_id,
      succeeded: 0,
      warnings: 0,
      failed: 0,
      bytes_uploaded: 0,
    };
    if (run.state in figure) figure[run.state] += 1;
    figure.bytes_uploaded += run.stats.bytes_uploaded;
    figures.set(key, figure);
  }
  return [...figures.values()];
}

/** Compressed on the way in. */
export const storedBy = (runs) =>
  Math.round(runs.reduce((sum, run) => sum + run.stats.bytes_uploaded, 0) * 0.91);

/** What the disk of the server holds, backups and all. */
const DISK = 860 * GB;
export const freeBeside = (stored) => Math.max(0, DISK - stored);

/** On these days before today the server was off at the hour it measures. */
const UNMEASURED = [41, 42, 43];

/** `GET /statistics/storage`: how full the server was on each day, and what each job holds. */
export function storage(runs, jobs, now, days, offsetMinutes) {
  const dayOf = (seconds) => Math.floor((seconds + offsetMinutes * MINUTE) / DAY);
  const today = dayOf(now);
  const first = Math.min(...runs.map((run) => dayOf(run.started_at)));
  const measured = [];
  for (let day = Math.max(first, today - days + 1); day <= today; day += 1) {
    if (UNMEASURED.includes(today - day)) continue;
    const stored = storedBy(runs.filter((run) => dayOf(run.started_at) <= day));
    measured.push({ day, stored_bytes: stored, free_bytes: freeBeside(stored) });
  }
  return {
    days: measured,
    jobs: jobs.map((job) => {
      const own = runs.filter((run) => run.job_id === job.id);
      const kept = own.filter((run) => run.restorable);
      return {
        job_id: job.id,
        device_id: job.device_id,
        snapshots: kept.length,
        latest_bytes: kept[0]?.stats.bytes ?? 0,
        bytes_uploaded: own
          .filter((run) => dayOf(run.started_at) > today - days)
          .reduce((sum, run) => sum + run.stats.bytes_uploaded, 0),
      };
    }),
  };
}

/** The entries of a folder in the backup `run`, or `null` for one that is not there. */
function entriesOf(run, path) {
  const found = FOLDERS[run.job_id]?.[path ?? ""];
  return (
    found?.map(({ daysBefore, time, ...entry }) => {
      const [hours, minutes] = time.split(":").map(Number);
      const day = Math.floor(run.started_at / DAY) - daysBefore;
      const modified = day * DAY + (hours * 60 + minutes) * MINUTE;
      return {
        ...entry,
        path: entry.path ?? `${path}/${entry.name}`,
        modified_ns: Math.min(modified, run.started_at - 10 * MINUTE) * 1e9,
      };
    }) ?? null
  );
}

/** `GET /snapshots/{id}/entries`; `null` for a folder that is not there. */
export function snapshotFolder(run, path) {
  const entries = entriesOf(run, path);
  return entries && { entries, next: null };
}

/** `GET /snapshots/{id}/search`. */
export function searchSnapshot(run, wanted, below) {
  const entries = Object.keys(FOLDERS[run.job_id] ?? {})
    .filter((path) => !below || path === below || path.startsWith(`${below}/`))
    .flatMap((path) => entriesOf(run, path))
    .filter((entry) => entry.name.toLowerCase().includes(wanted.toLowerCase()));
  return { entries, next: null };
}

/** `GET /devices/{id}/versions`: every backup in which the file was another one than before. */
export function versionsOf(runs, deviceId, path) {
  const folderOf = path.slice(0, path.lastIndexOf("/"));
  const versions = [];
  const own = runs.filter((run) => run.device_id === deviceId && run.restorable);
  for (const run of own) {
    const entry = entriesOf(run, folderOf)?.find((one) => one.path === path);
    if (!entry || versions.length === 6) continue;
    const last = versions.at(-1);
    // Somebody works on it every few days.
    if (last && last.backed_up_at - run.started_at < (2 + versions.length) * DAY) continue;
    versions.push({
      snapshot_id: run.id,
      job_id: run.job_id,
      backed_up_at: run.started_at,
      size: Math.round(entry.size * (1 - versions.length * 0.043)),
      modified_ns: Math.min(entry.modified_ns, (run.started_at - 95 * MINUTE) * 1e9),
    });
  }
  return { versions, more: false };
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
export const enrollment = (now) => ({
  invite: "https://backup.example.org/invite#K7QM2XR9HT4WBN6P",
  expires_at: now + 60 * MINUTE,
});
export const downloads = {
  targets: ["windows-x86_64", "linux-x86_64", "macos-aarch64", "macos-x86_64"],
  pin: null,
};

/** What the icon beside the clock of the Office PC shows (`Shown` in tray/src/window.rs). */
export function trayState({ runs, jobs }, texts) {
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
          last: runs.find((run) => run.job_id === id).state,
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
