// Where a page belongs, from the overview down: shown above its title, so everybody knows where they
// are and how to get back, however they came.

import { settingsAddress, type SettingsTab } from "./router";
import { TABS } from "./settingsCards";
import { text } from "./text";

export interface Crumb {
  to: string;
  name: string;
}

interface Named {
  id: number;
  name: string;
}

export const belowOverview = (): Crumb[] => [{ to: "/", name: text("nav.overview") }];

/** For what belongs to a computer, or to one of its jobs. */
export const belowDevice = (device: Named, job?: Named): Crumb[] => [
  ...belowOverview(),
  { to: `/devices/${String(device.id)}`, name: device.name },
  ...(job ? [{ to: `/jobs/${String(job.id)}`, name: job.name }] : []),
];

interface OfRun {
  deviceId: number;
  deviceName: string;
  jobId: number;
  jobName: string;
}

/** For one backup and what is in it. */
export const belowJobOf = (run: OfRun): Crumb[] =>
  belowDevice({ id: run.deviceId, name: run.deviceName }, { id: run.jobId, name: run.jobName });

export const belowHistory = (): Crumb[] => [{ to: "/runs", name: text("nav.runs") }];

export const belowSettings = (tab: SettingsTab): Crumb[] => {
  const known = TABS.find((one) => one.tab === tab);
  return [
    { to: "/settings", name: text("nav.settings") },
    ...(known ? [{ to: settingsAddress(tab), name: text(known.title) }] : []),
  ];
};
