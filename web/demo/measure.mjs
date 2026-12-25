// What the invented computers say about their folders: how much is in them, and whether a backup
// has all of it (`POST /devices/{id}/measure` and `/cover`).
const MB = 1e6;
const GB = 1e9;

/** What some folders hold; any other gets a size from its name, the same every time. */
const KNOWN = new Map([
  ["D:/Office", [31_480, 48.6 * GB]],
  ["D:/Photos", [24_915, 212 * GB]],
  ["D:/Music", [8_240, 61 * GB]],
  ["D:/Videos", [412, 318 * GB]],
]);

function sizeOf(path) {
  const known = KNOWN.get(path);
  if (known) return known;
  const number = [...path].reduce((sum, letter) => (sum * 31 + letter.codePointAt(0)) % 9_973, 7);
  return [640 + number, (1.2 + (number % 170) / 10) * GB];
}

/** What of each group is in the folders of whoever sets this up for the first time. */
const GROUPS = {
  temporary: [1_310, 0.9 * GB],
  development: [48_200, 7.4 * GB],
  browsers: [9_640, 2.1 * GB],
  downloads: [3, 1.6 * GB],
  models: [6, 38.5 * GB],
  machines: [0, 0],
};

const isBelow = (path, folder) => path === folder || path.startsWith(`${folder}/`);
const sum = (all, at) => all.reduce((total, one) => total + one[at], 0);

/** The groups count for as much as they would save, so they are in the whole as well. */
export function measure({ paths, groups = [] }, { bytesPerSecond }) {
  const folders = paths.map(sizeOf);
  const found = groups.map(({ id }) => [id, ...(GROUPS[id] ?? [0, 0])]);
  return {
    files: sum(folders, 0) + sum(found, 1),
    bytes: Math.round(sum(folders, 1) + sum(found, 2)),
    unreadable: 0,
    partial: false,
    groups: found.map(([id, files, bytes]) => ({ id, files, bytes })),
    bytes_per_second: bytesPerSecond,
  };
}

/** The folder of a job has two files that are newer than its last backup, a folder in it is
 * complete, a whole drive takes too long, and everything else is in no backup. */
export function cover(path, runs, jobs) {
  const [files, bytes] = sizeOf(path);
  const job = jobs.find((one) => one.paths.some((folder) => isBelow(path, folder)));
  const newest = runs.find((run) => run.job_id === job?.id && run.restorable && !run.image);
  const answer = {
    files,
    bytes: Math.round(bytes),
    covered: 0,
    unreadable: 0,
    partial: false,
    uncovered: [],
    snapshots: [],
  };
  const lacking = (names, why) =>
    names.map(([name, size]) => ({ path: `${path.replace(/\/$/, "")}/${name}`, size, why }));
  if (/^([A-Z]:)?\/?$/.test(path)) return { ...answer, covered: files, partial: true };
  if (!newest) {
    const some = [
      ["Taxes 2026.pdf", 2.4 * MB],
      ["Letters/Landlord.docx", 0.3 * MB],
      ["Scans/Passport.jpg", 5.1 * MB],
    ];
    return { ...answer, uncovered: lacking(some, "missing") };
  }
  const snapshots = [
    {
      snapshot_id: newest.id,
      job_id: job.id,
      job_name: job.name,
      backed_up_at: newest.started_at,
      kept: newest.kept !== undefined,
      damaged: false,
    },
  ];
  if (!job.paths.includes(path)) return { ...answer, covered: files, snapshots };
  const changed = [
    ["Budget 2027.xlsx", 0.4 * MB],
    ["Minutes.docx", 0.2 * MB],
  ];
  return {
    ...answer,
    covered: files - changed.length,
    uncovered: lacking(changed, "changed"),
    snapshots,
  };
}
