// The newest backup of each job that files can be taken from.

import type { Device, Job } from "./api";
import { newestRestorable } from "./JobRow";

interface Past {
  id: number;
  jobId: number;
  startedAt: number;
  restorable: boolean;
}

interface Known {
  jobs: Pick<Job, "id" | "name" | "deviceId" | "image">[];
  overview: { latest: Past[]; history: Past[] };
}

interface Newest {
  job: number;
  name: string;
  /** Null when none of the last weeks restores. The page of the job has the older ones. */
  run: { id: number; startedAt: number } | null;
}

/** Of the jobs of a computer that ever ran. */
export function newestOf(device: Pick<Device, "id">, { jobs, overview }: Known): Newest[] {
  const runs = [...overview.latest, ...overview.history];
  return jobs.flatMap(({ id, name, deviceId, image }) => {
    // The files of an image are behind its partitions and its ways back, on its own page.
    if (deviceId !== device.id || image) return [];
    const own = runs.filter(({ jobId }) => jobId === id);
    if (own.length === 0) return [];
    const newest = newestRestorable(own);
    return [{ job: id, name, run: own.find((run) => run.id === newest) ?? null }];
  });
}
