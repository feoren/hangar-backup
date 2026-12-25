// The newest backup of a computer that has a folder, for a link that only knows the two: the menu of
// the file manager, or a note somebody made.

import { fetchDevices, fetchFolder, fetchRuns, type Answer, type Device, type Run } from "./api";
import { typedPath } from "./paths";

/** How many backups are looked into, after the newest one of each job. */
const MOST_OLDER = 20;

/** The newest one of each job first, then the older ones, each part the newest first. */
export function inOrder(runs: Run[]): Run[] {
  const usable = runs
    .filter(({ restorable, image, damaged }) => restorable && !image && !damaged)
    .sort((one, other) => other.startedAt - one.startedAt);
  const first = usable.filter(
    (run, index) => usable.findIndex(({ jobId }) => jobId === run.jobId) === index,
  );
  return [...first, ...usable.filter((run) => !first.includes(run)).slice(0, MOST_OLDER)];
}

export interface Found {
  device: Device;
  path: string;
  /** `null` when none of them has it. */
  backup: number | null;
}

export async function findAt(id: number, asked: string): Promise<Answer<Found>> {
  const [devices, runs] = await Promise.all([
    fetchDevices(),
    fetchRuns({ job: null, before: null, device: id }),
  ]);
  if (!devices.ok) return devices;
  const device = devices.value.find((known) => known.id === id);
  if (!device) return { ok: false, error: "not_found" };
  if (!runs.ok) return runs;
  const path = typedPath(asked, device.platform);
  for (const { id: backup } of inOrder(runs.value)) {
    const folder = await fetchFolder(backup, path, null);
    if (folder.ok) return { ok: true, value: { device, path, backup } };
    // Not in this one, or not a path at all; anything else says nothing about the folder.
    if (folder.error !== "not_found" && folder.error !== "path") return folder;
  }
  return { ok: true, value: { device, path, backup: null } };
}
