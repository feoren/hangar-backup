// The newest backup of a computer that has a folder, for a link that only knows the two: the menu of
// the file manager, or a note somebody made.

import {
  fetchDevices,
  fetchFolder,
  fetchJobs,
  type Answer,
  type Device,
  type ErrorCode,
  type Job,
  type Run,
} from "./api";
import { NO_MOMENTS, olderMoments, type Moments } from "./moments";
import { typedPath } from "./paths";

/** How many backups are looked into, after the newest one of each job. */
const MOST_OLDER = 20;
/** So many pages of the history of a job are looked through for its next backup. */
const MOST_PAGES = 20;

/** After these every further question ends the same way. */
const ENDS: readonly ErrorCode[] = ["signed_out", "unreachable"];

/** The backups of one job that can be looked into, the newest first, fetched as they are needed. */
class Backups {
  private known: Moments = NO_MOMENTS;
  private pages = 0;
  private taken = 0;
  /** Why not all of them were seen: something was damaged, or could not be asked for. */
  skipped = false;
  error: ErrorCode | null = null;

  constructor(private readonly job: number) {}

  /** The next one, without taking it. */
  async next(): Promise<Run | null> {
    for (;;) {
      const run = this.known.runs[this.taken];
      if (run && !run.damaged) return run;
      if (run) {
        this.skipped = true;
        this.taken += 1;
        continue;
      }
      if (this.pages > 0 && this.known.before === null) return null;
      if (this.error !== null) return null;
      if (this.pages === MOST_PAGES) {
        this.skipped = true;
        return null;
      }
      const answer = await olderMoments(this.job, this.known);
      this.pages += 1;
      if (answer.ok) this.known = answer.value;
      else this.error = answer.error;
    }
  }

  take() {
    this.taken += 1;
  }
}

export interface Found {
  device: Device;
  path: string;
  /** `null` when none of those that were looked into has it. */
  backup: number | null;
  /** How many were looked into. */
  looked: number;
  /** Whether these were all there are. */
  all: boolean;
}

/** Looks into the newest backup of each job first, then into older ones, and goes on after one that
 * cannot be read. After a find it still looks into newer backups of the other jobs, which may have had
 * the folder later. */
export async function findAt(id: number, asked: string): Promise<Answer<Found>> {
  const [devices, jobs] = await Promise.all([fetchDevices(), fetchJobs()]);
  if (!devices.ok) return devices;
  const device = devices.value.find((known) => known.id === id);
  if (!device) return { ok: false, error: "not_found" };
  if (!jobs.ok) return jobs;
  const path = typedPath(asked, device.platform);
  // An image has no folders.
  const ofFiles = ({ deviceId, image }: Job) => deviceId === id && !image;
  const lists = jobs.value.filter(ofFiles).map((job) => new Backups(job.id));

  let looked = 0;
  const unread: ErrorCode[] = [];
  const has = async (run: Run) => {
    const folder = await fetchFolder(run.id, path, null);
    // Not in this one, or not a path at all; anything else says nothing about the folder.
    if (folder.ok || folder.error === "not_found" || folder.error === "path") looked += 1;
    else unread.push(folder.error);
    return folder.ok;
  };
  const errors = () => [...unread, ...lists.flatMap((list) => list.error ?? [])];
  const isOver = () => errors().some((error) => ENDS.includes(error));
  /** The newest one of the next ones of these lists. */
  const newest = async (some: Backups[]) => {
    const heads = await Promise.all(some.map(async (list) => ({ list, run: await list.next() })));
    return heads
      .flatMap(({ list, run }) => (run ? [{ list, run }] : []))
      .sort((one, other) => other.run.startedAt - one.run.startedAt)[0];
  };

  const first = new Set(lists);
  let older = 0;
  let found: Run | null = null;
  while (!isOver()) {
    const next = await newest(first.size > 0 ? [...first] : lists);
    if (!next && first.size > 0) {
      first.clear();
      continue;
    }
    if (!next || (found && next.run.startedAt <= found.startedAt)) break;
    if (!first.delete(next.list) && (older += 1) > MOST_OLDER) break;
    if (await has(next.run)) {
      found = next.run;
      first.clear();
    }
    next.list.take();
  }
  if (found) return { ok: true, value: { device, path, backup: found.id, looked, all: false } };
  const failed = errors();
  const error = failed.find((one) => ENDS.includes(one)) ?? failed[0];
  if (error !== undefined && (looked === 0 || isOver())) return { ok: false, error };
  const all = failed.length === 0 && older <= MOST_OLDER && !lists.some(({ skipped }) => skipped);
  return { ok: true, value: { device, path, backup: null, looked, all } };
}
