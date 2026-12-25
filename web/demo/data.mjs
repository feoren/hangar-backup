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
    job: job(3, 2, "Family files", ["C:/Users/Family/Documents", "C:/Users/Family/Scans"], 19 * 60),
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
    // The program that starts the database again did not work; the backup holds everything.
    ends: { 8: "noted" },
  },
];

const TB = 1e12;

/** The disk Windows starts from, backed up as a whole every Saturday night. Only made when asked
 * for: the pictures of the README show the jobs above. */
const SYSTEM_DISK = { serial: "KS24A0071836", bytes: 1_000_204_886_016 };
const DISK_PLAN = {
  job: {
    ...job(6, 1, "Whole computer", [], 22 * 60),
    schedules: [{ kind: "full", weekdays: [5], minute: 22 * 60 }],
    image: { source: "\\\\.\\PhysicalDrive0", disk: SYSTEM_DISK },
  },
  /** What is in use on it, and the least and the most that is new in a week. */
  used: 214 * GB,
  news: [3 * GB, 11 * GB],
};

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

/** When a boot stick wrote the disk of a computer back. */
const rescuedAt = (now) => now - 2.3 * DAY;

/** Three invented users and what everybody did in the last weeks, newest first. */
function makePeople(now, disks) {
  const members = [
    {
      id: 1,
      name: "Mara",
      state: "active",
      devices: [1, 2],
      second_factor: false,
      last_seen_at: now - 3 * 60 * MINUTE,
      invited_until: null,
    },
    {
      id: 2,
      name: "Jonas",
      state: "invited",
      devices: [3],
      second_factor: false,
      last_seen_at: null,
      invited_until: now + 19 * 60 * MINUTE,
    },
    {
      id: 3,
      name: "Studio help",
      state: "locked",
      devices: [],
      second_factor: true,
      last_seen_at: now - 34 * DAY,
      invited_until: null,
    },
  ];
  const done = [
    [now - 40 * MINUTE, null, "signed_in", null],
    [now - 170 * MINUTE, "Mara", "restored", "Documents, Office PC", 3],
    [now - 175 * MINUTE, "Mara", "downloaded", "Documents, Office PC"],
    [now - 180 * MINUTE, "Mara", "signed_in", null],
    [now - 300 * MINUTE, null, "member_added", "Jonas"],
    [now - 1.2 * DAY, null, "sign_in_failed", null],
    [now - 1.3 * DAY, null, "sign_in_failed", null, null, "member"],
    [now - 1.4 * DAY, null, "code_missing", null, 5],
    [now - 2 * DAY, null, "backups_deleted", null, 4],
    [now - 2.1 * DAY, null, "retention_shortened", "Documents, Office PC"],
    [now - 33 * DAY, null, "member_locked", "Studio help"],
    [now - 34 * DAY, "Studio help", "signed_in", null],
    [now - 41 * DAY, null, "member_added", "Studio help"],
    [now - 40 * DAY, "Studio help", "second_factor_on", null],
    [now - 43 * DAY, null, "member_added", "Mara"],
  ];
  if (disks) {
    const [stick, device] = [[null, "stick"], "Office PC"];
    done.push(
      [rescuedAt(now) - 65 * MINUTE, null, "rescue_code", device],
      [rescuedAt(now) - 52 * MINUTE, null, "rescue_session", device, ...stick, "192.0.2.44"],
      [rescuedAt(now) - 50 * MINUTE, null, "rescue_read", device, ...stick],
      [rescuedAt(now) + 48 * MINUTE, null, "rescue_restored", device, ...stick],
    );
  }
  // The admin looks in every day.
  for (let day = 1; day < 60; day += 1)
    done.push([now - (day - 0.1) * DAY, null, "signed_in", null]);
  const deeds = done
    .sort(([one], [other]) => other - one)
    .map(([at, member, deed, about, count = null, role, address], index) => ({
      id: done.length - index,
      at: Math.round(at),
      role: role ?? (member ? "member" : "admin"),
      member,
      deed,
      about,
      count,
      ...(address && { address }),
    }));
  return { members, deeds };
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

const LOCKED = {
  message: "another program is using it",
  reason: { code: "file_in_use" },
};

/** The folders of each job's backups, by path; `""` is where a backup starts. A time is written as
 * days before the backup and a time of day. */
const FOLDERS = {
  1: {
    "": [folder("Office", 0, "10:48", "D:/Office")],
    "D:/Office": [
      folder("Contracts", 3, "09:12"),
      folder("Invoices 2026", 1, "16:40"),
      folder("Meeting notes", 0, "10:48"),
      folder("Recordings", 7, "17:20"),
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
    "D:/Office/Recordings": [
      file("Training part 1.mp4", 18_400_000_000, 96, "16:05"),
      file("Training part 2.mp4", 11_200_000_000, 95, "15:40"),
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
      file("Harbor.jpg", 6_120_000, 4, "11:20"),
      file("Morning.jpg", 4_980_000, 4, "09:10"),
      file("Mountains.jpg", 7_240_000, 4, "12:05"),
      file("Route.pdf", 412_000, 5, "20:31"),
      file("Sunset.jpg", 4_410_000, 4, "18:22"),
    ],
  },
  3: {
    "": [
      folder("Documents", 1, "18:05", "C:/Users/Family/Documents"),
      folder("Scans", 4, "18:20", "C:/Users/Family/Scans"),
    ],
    "C:/Users/Family/Scans": [],
    "C:/Users/Family/Documents": [
      folder("Recipes", 12, "12:40"),
      folder("School", 1, "18:05"),
      file("Address list.xlsx", 42_100, 30, "20:12"),
      file("Holiday plan.docx", 61_700, 2, "21:03"),
    ],
    "C:/Users/Family/Documents/Recipes": [
      file("Apple pie.docx", 38_200, 12, "12:40"),
      file("Pumpkin soup.docx", 35_900, 51, "17:15"),
    ],
    "C:/Users/Family/Documents/School": [file("Timetable.pdf", 120_400, 1, "18:05")],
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

/** Files that were deleted: in the backups made at least that many days before the newest one. */
const GONE = {
  1: { "D:/Office": [{ ...file("Price list 2025.xlsx", 74_600, 120, "13:20"), gone: 1 }] },
  2: { "D:/Photos/Birthday": [{ ...file("Balloons.jpg", 4_050_000, 19, "19:12"), gone: 6 }] },
  3: {
    "C:/Users/Family/Scans": [
      { ...file("Insurance.pdf", 640_000, 120, "18:02"), gone: 3 },
      { ...file("Tax return 2025.pdf", 1_310_000, 33, "19:47"), gone: 3 },
    ],
    "C:/Users/Family/Documents": [
      { ...file("Rental contract.pdf", 512_000, 260, "10:44"), gone: 9 },
    ],
  },
  4: { "/Users/studio": [{ ...file("Sketches.pdf", 7_300_000, 21, "16:31"), gone: 1 }] },
};
/** How many days before the newest one a backup was made; none for those made since. */
const AGES = new WeakMap();

/** Files that came when they were changed last; every other one was there before. */
const NEW = new Set([
  "2026-1041.pdf",
  "2026-1042.pdf",
  "2026-1043.pdf",
  "Boat.jpg",
  "Sunset.jpg",
  "Cake.jpg",
  "Everyone.jpg",
  "Timetable.pdf",
]);

function folder(name, daysBefore, time, path) {
  return { name, type: "directory", size: null, daysBefore, time, path };
}

function file(name, size, daysBefore, time) {
  return { name, type: "file", size, daysBefore, time };
}

const part = (number, bytes, file_system, mounts = []) => ({
  number,
  offset: 0,
  bytes,
  file_system,
  mounts,
});
const disk = (path, model, serial, bytes, partitions, more = {}) => ({
  path,
  model,
  id: { serial, bytes },
  sector: 512,
  removable: false,
  system: false,
  partitions,
  no_backup: null,
  no_restore: null,
  ...more,
});

/** What a computer says about its disks, by its id. The makers do not exist. */
export const DISKS = {
  1: [
    disk(
      "\\\\.\\PhysicalDrive0",
      "Kestrel SSD 1TB",
      SYSTEM_DISK.serial,
      SYSTEM_DISK.bytes,
      [
        part(1, 105 * MB, "FAT32"),
        part(2, 17 * MB, null),
        part(3, 999.2 * GB, "NTFS", ["C:\\"]),
        part(4, 850 * MB, "NTFS"),
      ],
      { system: true, no_restore: "system" },
    ),
    disk(
      "\\\\.\\PhysicalDrive1",
      "Kestrel HDD 2TB",
      "KH19C0440215",
      2_000_398_934_016,
      [part(1, 2 * TB, "NTFS", ["D:\\"])],
      { no_restore: "in_use" },
    ),
    disk("\\\\.\\PhysicalDrive2", "Marlin SSD 2TB", "ML7730019", 2_000_398_934_016, []),
    disk(
      "\\\\.\\PhysicalDrive3",
      "USB Card Reader",
      "",
      62.5 * GB,
      [part(1, 62.5 * GB, "exFAT", ["E:\\"])],
      { removable: true, no_backup: "no_identity", no_restore: "no_identity" },
    ),
  ],
  4: [
    disk(
      "/dev/nvme0n1",
      "Kestrel SSD 500GB",
      "KS22B0015507",
      500_107_862_016,
      [part(1, 537 * MB, "vfat", ["/boot/efi"]), part(2, 499 * GB, "ext4", ["/"])],
      { system: true, no_backup: "system", no_restore: "system" },
    ),
    disk(
      "/dev/sda",
      "Marlin HDD 4TB",
      "ML4410872",
      4_000_787_030_016,
      [part(1, 4 * TB, "ext4", ["/srv"])],
      { no_backup: "in_use", no_restore: "in_use" },
    ),
    disk("/dev/sdb", "Marlin HDD 4TB", "ML4410991", 4_000_787_030_016, [part(1, 4 * TB, "ext4")]),
  ],
};

/** The partitions in the image of the system disk. */
export const IMAGE_PARTITIONS = [
  { number: 1, bytes: 105 * MB, file_system: "FAT32", label: null, readable: false },
  { number: 2, bytes: 17 * MB, file_system: null, label: null, readable: false },
  { number: 3, bytes: 999.2 * GB, file_system: "NTFS", label: "Windows", readable: true },
  { number: 4, bytes: 850 * MB, file_system: "NTFS", label: null, readable: true },
];

/** The folders of its largest partition, by path. */
const IMAGE_FOLDERS = {
  "": [
    folder("Program Files", 12, "09:20"),
    folder("Users", 90, "18:02"),
    folder("Windows", 3, "03:14"),
    file("pagefile.sys", 8_589_934_592, 0, "07:58"),
  ],
  "Program Files": [folder("Accounting", 33, "10:12"), folder("Mail", 12, "09:20")],
  "Program Files/Accounting": [
    file("Accounting.exe", 48_200_000, 33, "10:12"),
    { ...file("Help.chm", 6_100_000, 33, "10:12"), unreadable: "compressed" },
  ],
  "Program Files/Mail": [file("Mail.exe", 31_700_000, 12, "09:20")],
  Users: [
    folder("Office", 0, "17:46"),
    { ...folder("All Users", 400, "12:00"), kind: "link", unreadable: "link" },
  ],
  "Users/Office": [
    folder("Desktop", 1, "16:31"),
    folder("Documents", 0, "17:46"),
    { ...file("Private.key", 3_300, 210, "08:44"), unreadable: "encrypted" },
  ],
  "Users/Office/Desktop": [file("To do.txt", 1_240, 1, "16:31")],
  "Users/Office/Documents": [
    file("Client list.xlsx", 212_000, 0, "17:46"),
    file("Letterhead.docx", 58_400, 77, "11:05"),
  ],
  Windows: [folder("Fonts", 60, "13:00"), file("win.ini", 92, 400, "12:00")],
  "Windows/Fonts": Array.from({ length: 130 }, (_, index) =>
    file(`Typeface ${String(index + 1).padStart(3, "0")}.ttf`, 180_000 + index * 910, 60, "13:00"),
  ),
};
const IMAGE_PAGE = 100;

/** What lies at a path of the image, or the code the server refuses it with. */
export function inImage(partition, asked) {
  const path = asked.split("/").filter(Boolean).join("/");
  const part = IMAGE_PARTITIONS.find(({ number }) => number === partition);
  if (!part) return { code: "not_found" };
  if (!part.readable) return { code: "image_unsupported" };
  const folders = partition === 3 ? IMAGE_FOLDERS : { "": [] };
  if (path === "") return { folder: folders[""] };
  const at = path.lastIndexOf("/");
  const name = path.slice(at + 1);
  const entry = folders[path.slice(0, Math.max(at, 0))]?.find((one) => one.name === name);
  if (!entry) return { code: "not_found" };
  if (entry.unreadable) return { code: `image_${entry.unreadable}` };
  return entry.type === "directory" ? { folder: folders[path] ?? [] } : { file: entry };
}

/** A part of a folder in the image; `undefined` for a place that is none. */
export function imageFolder(run, names, cursor) {
  const from = Number(cursor ?? 0);
  if (!Number.isInteger(from) || from < 0 || from > names.length) return undefined;
  const midnight = Math.floor(run.started_at / DAY) * DAY;
  return {
    entries: names.slice(from, from + IMAGE_PAGE).map((one) => ({
      name: one.name,
      kind: one.kind ?? (one.type === "directory" ? "folder" : "file"),
      size: one.size,
      modified_ms: (midnight - one.daysBefore * DAY + minutesOf(one.time) * MINUTE) * 1000,
      ...(one.unreadable && { unreadable: one.unreadable }),
    })),
    next: from + IMAGE_PAGE < names.length ? String(from + IMAGE_PAGE) : null,
  };
}
const minutesOf = (time) => {
  const [hours, minutes] = time.split(":").map(Number);
  return hours * 60 + minutes;
};

/** What a run says about its end, in English and as a code. */
function whyOf(end) {
  if (end === "failed") {
    return { message: "the server cannot be reached", reason: { code: "server_unreachable" } };
  }
  return end === "noted"
    ? {
        message: "the program after the backup: it ended with exit code 1",
        reason: { code: "hook_after_exit", detail: "1" },
      }
    : { message: null };
}

/** What somebody looking at the demo finds beside the calm days: something to look into. */
const ALARM = { job: 4, changed: 14_210, removed: 3_020 };

/**
 * Everything the invented server knows. `now` is its clock, `offsetMinutes` how far the clock of
 * the reader is from UTC, so that backups are made at the same time of day everywhere.
 */
export function makeData({ now = NOW, offsetMinutes = 0, version = "0.2.0", disks = false } = {}) {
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
    can_try: true,
    can_folders: true,
    can_drives: true,
    can_pause: true,
    can_wake: true,
    can_no_links: true,
    can_disks: true,
    can_measure: true,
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
    const end = ends[daysAgo] ?? "succeeded";
    const state = end === "noted" ? "warnings" : end;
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
    const skipped = end === "warnings" ? 2 : 0;
    const files = Math.round(source.files * part);
    return {
      job_id: job.id,
      job_name: job.name,
      device_id: job.device_id,
      device_name: devices.find(({ id }) => id === job.device_id).name,
      kind,
      trigger: "schedule",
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
      ...whyOf(end),
      restorable: !failed,
      warnings:
        skipped === 0
          ? []
          : ["Mail/archive.pst", "Mail/calendar.pst"].map((name) => ({
              path: `${job.paths[0]}/${name}`,
              ...LOCKED,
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
    if (disks) made.push(...backUpDisk());
    made.sort((one, other) => one.started_at - other.started_at);
    // Newest first, as the server lists them.
    return made.map((run, index) => ({ id: index + 1, ...run })).reverse();
  }

  function backUpDisk() {
    const { job, used, news } = DISK_PLAN;
    // Its own dice, so that the other jobs stay as they are.
    const roll = dice(20_261_224);
    const made = [];
    for (let daysAgo = DAYS; daysAgo >= 0; daysAgo -= 1) {
      const startedAt = at(daysAgo, job.schedules[0].minute);
      if ((today - daysAgo + 3) % 7 !== 5 || startedAt >= now) continue;
      const fresh = Math.round(news[0] + (news[1] - news[0]) * roll());
      made.push({
        job_id: job.id,
        job_name: job.name,
        device_id: job.device_id,
        device_name: "Office PC",
        kind: "full",
        trigger: "schedule",
        state: "succeeded",
        started_at: startedAt,
        finished_at: startedAt + Math.round(SYSTEM_DISK.bytes / (160 * MB)),
        stats: {
          files: 1,
          folders: 0,
          bytes: SYSTEM_DISK.bytes,
          files_read: 1,
          bytes_read: SYSTEM_DISK.bytes,
          bytes_uploaded: made.length === 0 ? Math.round(used * 0.8) : fresh,
          files_skipped: 0,
        },
        current_path: null,
        message: null,
        restorable: true,
        image: true,
        warnings: [],
      });
    }
    return made;
  }

  // Every backup with its warnings, newest first.
  const runs = backUpEverything();
  for (const { job } of PLANS) {
    const own = runs.filter((run) => run.job_id === job.id);
    for (const run of own) {
      AGES.set(run, Math.round((own[0].started_at - run.started_at) / DAY));
    }
  }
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
      device_id: source.device_id,
      device_name: source.device_name,
      ordered_at: now - 5 * 60 * MINUTE + 11 * MINUTE,
      state: "succeeded",
      kept: 0,
      progress: null,
    },
  ];

  if (disks) {
    const image = runs.find((run) => run.image && run.started_at < rescuedAt(now));
    restores.push({
      id: 2,
      snapshot_id: image.id,
      job_name: image.job_name,
      snapshot_at: image.started_at,
      device_id: image.device_id,
      device_name: image.device_name,
      ordered_at: rescuedAt(now) - 50 * MINUTE,
      state: "succeeded",
      kept: 0,
      progress: null,
      rescue: true,
      rescue_disk: SYSTEM_DISK,
    });
  }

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

  // A folder of the laptop that has been empty since a few days.
  const concerns = [
    {
      id: 1,
      job_id: PLANS[2].job.id,
      at: now - 4 * DAY,
      what: "folder_empty",
      path: PLANS[2].job.paths[1],
    },
  ];

  const people = makePeople(now, disks);

  // Every job proved a few days ago that its files come back.
  const trials = PLANS.map(({ job }, index) => {
    const tried = runs.find((run) => run.job_id === job.id && run.started_at < now - 2 * DAY);
    return {
      job_id: job.id,
      snapshot_id: tried.id,
      finished_at: now - (2 * DAY + index * 47 * MINUTE),
      files: 5,
      bytes: Math.round((31 + index * 17) * MB),
      failed: 0,
      message: null,
    };
  });

  return {
    trials,
    people,
    devices,
    jobs: structuredClone([...PLANS, ...(disks ? [DISK_PLAN] : [])].map((plan) => plan.job)),
    runs,
    restores,
    alarm,
    concerns,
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
    // With every file in it, a backup is one that succeeded, whatever the script after it did.
    const isNoted = run.state === "warnings" && run.stats.files_skipped === 0;
    const state = isNoted ? "succeeded" : run.state;
    if (state in figure) figure[state] += 1;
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
  const age = AGES.get(run) ?? -1;
  const gone = (GONE[run.job_id]?.[path ?? ""] ?? []).filter((one) => age >= one.gone);
  return (
    found?.concat(gone).map(({ name, type, size, daysBefore, time, path: whole }) => {
      const [hours, minutes] = time.split(":").map(Number);
      const day = Math.floor(run.started_at / DAY) - daysBefore;
      const modified = day * DAY + (hours * 60 + minutes) * MINUTE;
      return {
        name,
        type,
        size,
        path: whole ?? `${path}/${name}`,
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

/** Where whole paths are listed, no name stands beside them. */
const unnamed = (entry) =>
  Object.fromEntries(Object.entries(entry).filter(([key]) => key !== "name"));

/** Every file of a backup. */
const filesOf = (run) =>
  Object.keys(FOLDERS[run.job_id] ?? {})
    .flatMap((path) => entriesOf(run, path))
    .filter(({ type }) => type === "file");

export const isFileOf = (run, path) => filesOf(run).some((one) => one.path === path);

/** What a computer turned upside down looks like: far more than anybody changes in a day. */
function flood({ changed, removed }) {
  const one = (what) => (_, index) => ({
    what,
    path: `/Users/studio/Archive/Scan ${String(index + 1).padStart(5, "0")}.${what === "changed" ? "tif" : "jpg"}`,
    type: "file",
    size: 1_840_000 + ((index * 7_919) % 900_000),
    size_before: what === "changed" ? 1_790_000 + ((index * 6_151) % 900_000) : null,
    modified_ns: 0,
  });
  return [
    ...Array.from({ length: changed }, one("changed")),
    ...Array.from({ length: removed }, one("removed")),
  ];
}

const CHANGES_PER_PAGE = 500;
/** `GET /snapshots/{id}/changes`; `null` when `older` is none of the same job from before. */
export function changesOf(newer, older, alarm, cursor) {
  if (older?.job_id !== newer.job_id || older.started_at >= newer.started_at) return null;
  const now = filesOf(newer);
  const there = new Set(now.map(({ path }) => path));
  const all = [
    ...now
      .filter((entry) => entry.modified_ns > older.started_at * 1e9)
      .map((entry) =>
        NEW.has(entry.name)
          ? { ...entry, what: "added", size_before: null }
          : { ...entry, what: "changed", size_before: Math.round(entry.size * 0.957) },
      ),
    ...filesOf(older)
      .filter(({ path }) => !there.has(path))
      .map((entry) => ({ ...entry, what: "removed", size_before: null })),
    ...(alarm && newer.id === alarm.id
      ? flood(alarm).map((one) => ({ ...one, modified_ns: (newer.started_at - 3_600) * 1e9 }))
      : []),
  ].map(unnamed);
  const from = Number(cursor ?? 0);
  const to = from + CHANGES_PER_PAGE;
  return { changes: all.slice(from, to), next: to < all.length ? String(to) : null };
}

const RUNS_PER_SEARCH = 12;
/** `GET /devices/{id}/search`: newest first, a path only where it is met first. */
export function searchDevice(runs, deviceId, wanted, cursor) {
  const own = runs.filter((run) => run.device_id === deviceId && run.restorable);
  const from = Number(cursor ?? 0);
  const to = Math.min(own.length, from + RUNS_PER_SEARCH);
  const known = new Map();
  own.slice(0, to).forEach((run, index) => {
    for (const entry of searchSnapshot(run, wanted, null).entries.map(unnamed)) {
      if (known.has(entry.path)) continue;
      known.set(entry.path, {
        index,
        found: {
          ...entry,
          snapshot_id: run.id,
          job_id: run.job_id,
          backed_up_at: run.started_at,
          in_newest: run === own.find((other) => other.job_id === run.job_id),
        },
      });
    }
  });
  return {
    found: [...known.values()].filter(({ index }) => index >= from).map(({ found }) => found),
    next: to < own.length ? String(to) : null,
    searched: to,
    total: own.length,
    incomplete: false,
  };
}

const TEXTS = {
  txt: "Ideas\n\nA calmer start page\nFewer colors, more space\nAsk Robin about the pictures\n",
  php: "<?php\n\nreturn [\n    'name' => 'Example shop',\n    'currency' => 'EUR',\n];\n",
  html: '<!doctype html>\n<html lang="en">\n  <head>\n    <title>Example</title>\n  </head>\n  <body>\n    <h1>Example</h1>\n  </body>\n</html>\n',
};

/** Notes somebody goes on with: every backup has them a little further. */
function notesOf({ id, started_at: at }) {
  const pick = (...all) => all[id % all.length];
  const day = (later) => new Date((at + later * DAY) * 1000).toISOString().slice(0, 10);
  const line = (index) => `${index + 1}. ${NOTES[index % NOTES.length]}`;
  return [
    "# Weekly",
    "",
    `As of ${day(0)}`,
    "",
    `- Offers: ${pick("two", "three", "four")} sent, ${pick("none", "one")} answered`,
    `- The printer is ${pick("broken", "ordered again", "repaired")}`,
    `- Next meeting on ${day(5)} at ${pick("10:00", "14:30")}`,
    ...(id % 2 === 0 ? ["- Robin brings the photos"] : []),
    "",
    "## Agreed",
    "",
    ...Array.from({ length: 14 }, (_, index) => line(index)),
    "",
    "## Open",
    "",
    `- ${pick("Ask for the new contract", "Sign the new contract", "File the new contract")}`,
    "- Water the plants on Friday",
    "",
  ].join("\n");
}

const NOTES = [
  "Everybody writes down what is finished",
  "The door is locked by whoever leaves last",
  "Invoices go out on the first of the month",
  "Photos are sorted once a week",
  "The archive stays as it is",
];

/** What somebody could have chosen for the four computers. */
const LOOKS = {
  1: { group: "Work", icon: "work", color: "blue", position: -3 },
  2: { group: "Home", icon: "laptop", color: "orange", position: -1 },
  3: { group: "Work", icon: "laptop", color: "teal", position: -2 },
  4: { group: "Home", icon: "server", color: "violet", position: 0 },
};
export const lookOf = (id, grouped) =>
  (grouped && LOOKS[id]) || { group: null, icon: "computer", color: "none", position: 0 };

/** `GET /snapshots/{id}/preview`: its type and, of a text, what is in it; `null` for none. */
export function previewOf(path, run) {
  const ending = path.slice(path.lastIndexOf(".") + 1).toLowerCase();
  if (["jpg", "png", "tif"].includes(ending)) return { type: "image/webp" };
  if (ending === "pdf") return { type: "application/pdf" };
  const text = ending === "md" ? notesOf(run) : TEXTS[ending];
  return text === undefined ? null : { type: "text/plain; charset=utf-8", text };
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

/** How much of a folder each folder in it takes; every other one takes the same small part. */
const SHARES = { Recordings: 30, "Invoices 2026": 7, Contracts: 5, "Lake weekend": 4, Website: 3 };

/** `GET /jobs/{id}/large`; `null` for a path that is no folder of the backup. */
export function large(run, path) {
  const entries = entriesOf(run, path);
  if (!entries) return null;
  const whole = sizeOf(run, path);
  const share = ({ name, type, size }) =>
    type === "directory" ? (SHARES[name] ?? 1) * 1e9 : (size ?? 0);
  const all = entries.reduce((sum, entry) => sum + share(entry), 0);
  return {
    snapshot_id: run.id,
    items: entries
      .map((entry) => ({
        path: entry.path,
        is_folder: entry.type === "directory",
        bytes: Math.round((whole * share(entry)) / all),
        files: entry.type === "directory" ? Math.round((run.stats.files * share(entry)) / all) : 1,
      }))
      .sort((one, other) => other.bytes - one.bytes),
    total_bytes: whole,
  };
}

/** What a folder of a backup takes: its part of the one above, down from the whole backup. */
function sizeOf(run, path) {
  if (!path || entriesOf(run, null).some((top) => top.path === path)) return run.stats.bytes;
  const above = large(run, path.slice(0, path.lastIndexOf("/")));
  return above?.items.find((item) => item.path === path)?.bytes ?? run.stats.bytes;
}

const known = (kind, path, user, exclude = []) => ({ kind, path, user, exclude });
const CHROME = "C:/Users/Alex/AppData/Local/Google/Chrome/User Data";
const drive = (path, label, volume, size, free, more = {}) => ({
  path,
  label,
  volume,
  removable: false,
  system: false,
  size,
  free,
  ...more,
});

/** What each computer says about its usual folders and its drives. */
const PLACES = {
  1: {
    folders: [
      known("documents", "C:/Users/Alex/Documents", "Alex"),
      known("pictures", "C:/Users/Alex/Pictures", "Alex"),
      known("desktop", "C:/Users/Alex/Desktop", "Alex"),
      known("browser", CHROME, "Alex", [`${CHROME}/**/Cache`, `${CHROME}/**/Code Cache`]),
      known("saved_games", "C:/Users/Alex/Saved Games", "Alex"),
    ],
    drives: [
      drive("C:", null, "1c4e-77a0", 512 * GB, 214 * GB, { system: true }),
      drive("D:", "Data", "5b21-90fe", 2_000 * GB, 1_120 * GB),
      drive("E:", "Travel disk", "7a1b-22d4", 1_000 * GB, 640 * GB, { removable: true }),
    ],
  },
  2: {
    folders: [
      known("documents", "C:/Users/Family/Documents", "Family"),
      known("pictures", "C:/Users/Family/Pictures", "Family"),
      known("documents", "C:/Users/Mia/Documents", "Mia"),
      known("pictures", "C:/Users/Mia/Pictures", "Mia"),
    ],
    drives: [drive("C:", null, "8f03-14bc", 512 * GB, 96 * GB, { system: true })],
  },
  3: {
    folders: [
      known("documents", "/Users/studio/Documents", "studio"),
      known("pictures", "/Users/studio/Pictures", "studio"),
    ],
    drives: [drive("/", "Macintosh HD", "a7", 1_000 * GB, 400 * GB, { system: true })],
  },
  4: { folders: [], drives: [drive("/", null, "c9", 250 * GB, 90 * GB, { system: true })] },
};

/** `GET /devices/{id}/suggestions`, from the jobs that are on and what nobody wants to hear of. */
export function suggestions(deviceId, jobs, hidden, seenMs) {
  const own = jobs.filter((job) => job.device_id === deviceId && job.enabled);
  const covered = (path) =>
    own.some(
      (job) =>
        job.paths.some((one) => path === one || path.startsWith(`${one}/`)) &&
        !job.excludes.includes(path),
    );
  const said = (place) => ({
    ...place,
    covered: covered(place.path),
    hidden: hidden.includes(place.path),
  });
  const { folders, drives } = PLACES[deviceId] ?? { folders: [], drives: [] };
  return { seen_ms: seenMs, folders: folders.map(said), drives: drives.map(said) };
}

/** What else the folder picker sees on each computer, beside its usual folders. */
const OTHERS = {
  1: [
    "C:/Program Files",
    "C:/Users/Default",
    "C:/Users/Public",
    ...["Music", "Office", "Photos", "Videos"].map((name) => `D:/${name}`),
    ...["Camera", "Notes"].map((name) => `E:/${name}`),
  ],
  2: ["C:/Program Files", "C:/Users/Public"],
  3: ["/Applications", "/Users/Shared"],
  4: ["/etc", "/home", "/srv/www"],
};

/** `POST /devices/{id}/browse`; `null` for a folder that is not there. */
export function browse(deviceId, path) {
  const usual = (PLACES[deviceId]?.folders ?? []).map((place) => place.path);
  const all = [...(OTHERS[deviceId] ?? []), ...usual];
  const oneRoot = all.some((one) => one.startsWith("/"));
  const start = path?.replace(/\/?$/, "/") ?? "";
  const entry = (name) => ({ path: `${start}${name}`, name, is_folder: true, size: null });
  // Without drives there is one place where everything begins.
  if (oneRoot && !path) return { entries: [entry("/")], more: false };
  const below = all.filter((one) => one.startsWith(start));
  if (below.length === 0 && !all.includes(path)) return null;
  const names = new Set(below.map((one) => one.slice(start.length).split("/")[0]));
  return { entries: [...names].sort().map(entry), more: false };
}

/** A server behind a proxy with a certificate of its own: no fingerprint, no pin. */
export const enrollment = (now) => ({
  invite: "https://backup.example.org/invite#K7QM2XR9HT4WBN6P",
  expires_at: now + 60 * MINUTE,
});
export const downloads = {
  targets: ["windows-x86_64", "linux-x86_64", "macos-aarch64", "macos-x86_64"],
  pin: null,
  fingerprint: "7a027ea4ab80fe222822766d925e3e1d72a7a47e252d8640b2f5af9c1073c338",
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
