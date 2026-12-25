// The computers and their jobs, for what lets somebody choose among them.

import { fetchDevices, fetchJobs, type Answer, type Device, type Job } from "./api";

export interface Known {
  devices: Device[];
  jobs: Job[];
}

export async function fetchKnown(): Promise<Answer<Known>> {
  const [devices, jobs] = await Promise.all([fetchDevices(), fetchJobs()]);
  if (!devices.ok) return devices;
  if (!jobs.ok) return jobs;
  return { ok: true, value: { devices: devices.value, jobs: jobs.value } };
}
