// The first steps, from the password to the first backup. Where somebody is follows from what the
// server has, so it goes on there after a reload and on another computer too.

import type { Device, Job, Overview } from "./api";

export const STEPS = ["password", "key", "computer", "job", "backup"] as const;
export type Step = (typeof STEPS)[number];

interface Known {
  devices: Device[];
  jobs: Job[];
  overview: Pick<Overview, "snapshots" | "latest" | "running">;
}

const hasBackup = ({ overview }: Pick<Known, "overview">) =>
  overview.snapshots > 0 || overview.latest.some(({ restorable }) => restorable);

/** Nothing is backed up yet and nothing is about to be: the first steps are still to be done. */
export const isFirstTime = (known: Pick<Known, "overview">) =>
  !hasBackup(known) && known.overview.running.length === 0;

const newest = <T extends { id: number }>(some: T[]) =>
  some.reduce<T | undefined>((last, one) => (last && last.id > one.id ? last : one), undefined);

export type Place =
  | { step: "key" | "computer" | "done" }
  | { step: "job"; device: Device }
  | { step: "backup"; device: Device; job: Job };

/** `keyDone` also when somebody puts the key off for now. Whoever has a computer already went on
 * without it, which holds after a reload too. */
export function placeOf(known: Known, keyDone: boolean): Place {
  if (hasBackup(known)) return { step: "done" };
  const there = known.devices.filter(({ detached }) => !detached);
  if (!keyDone && there.length === 0) return { step: "key" };
  const jobs = known.jobs.filter(({ deviceId }) => there.some(({ id }) => id === deviceId));
  // What is running, else what was made last.
  const runs = (job: Job) => known.overview.running.some(({ jobId }) => jobId === job.id);
  const job = jobs.find(runs) ?? newest(jobs);
  const own = there.find(({ id }) => id === job?.deviceId);
  if (job && own) return { step: "backup", device: own, job };
  // One that is off tells nothing about its folders.
  const device = newest(there.filter(({ online }) => online)) ?? newest(there);
  return device ? { step: "job", device } : { step: "computer" };
}
