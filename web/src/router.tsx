// The address bar says which page is shown, so back, reload and bookmarks work.

import { useSyncExternalStore, type ReactNode } from "react";

export const RUN_RESULTS = ["trouble", "complete"] as const;
export type RunResult = (typeof RUN_RESULTS)[number];

/** Which backups the history shows; `null` is all of them. */
export interface RunFilter {
  device: number | null;
  job: number | null;
  result: RunResult | null;
}

/** The parts of the settings, each at an address of its own. */
export const SETTINGS_TABS = ["told", "safe", "people", "access"] as const;
export type SettingsTab = (typeof SETTINGS_TABS)[number];

export type Route =
  | { page: "overview" | "statistics" | "activity" | "emergency" | "drill" | "start" | "missing" }
  /** A shared file, for whoever has its link; nobody is signed in there. */
  | { page: "share" }
  /** A search through all backups of every device. */
  | { page: "find"; query: string }
  /** Without a tab the first one there is; `card` is the one somebody came for. */
  | { page: "settings"; tab: SettingsTab | null; card: string | null }
  /** Making the same job on other computers. */
  | { page: "transfer"; id: number }
  | {
      page: "device" | "device_settings" | "job" | "edit_job" | "run" | "restore" | "rescue";
      id: number;
    }
  /** The history, all of it or only what fits. */
  | ({ page: "runs" } & RunFilter)
  /** With folders the job starts with. */
  | { page: "new_job"; id: number; paths: string[] }
  /** What takes the most space in a job. */
  | { page: "large"; id: number; path: string | null }
  /** With a partition it is a folder inside the image of a disk. */
  | { page: "snapshot"; id: number; path: string | null; partition: number | null }
  /** Whether all of a folder is backed up, before somebody deletes it. */
  | { page: "cover"; id: number; path: string | null }
  /** The newest backup that has a folder, opened there. */
  | { page: "at"; id: number; path: string }
  /** The earlier states of one file of a device. */
  | { page: "versions"; id: number; path: string }
  /** What is different in a backup from an older one, by default from the one before. */
  | { page: "changes"; id: number; since: number | null }
  /** A search through all backups of a device. */
  | { page: "search"; id: number; query: string }
  /** Moving the jobs of a device to a new one, and how that goes on the new one. */
  | { page: "move"; id: number }
  | { page: "moved"; id: number; jobs: number[]; restores: number[] };

const PATTERNS = [
  ["device", /^\/devices\/(\d{1,15})$/],
  ["device_settings", /^\/devices\/(\d{1,15})\/settings$/],
  ["new_job", /^\/devices\/(\d{1,15})\/new-job$/],
  ["job", /^\/jobs\/(\d{1,15})$/],
  ["large", /^\/jobs\/(\d{1,15})\/large$/],
  ["transfer", /^\/jobs\/(\d{1,15})\/transfer$/],
  ["edit_job", /^\/jobs\/(\d{1,15})\/edit$/],
  ["run", /^\/runs\/(\d{1,15})$/],
  ["restore", /^\/restores\/(\d{1,15})$/],
  ["snapshot", /^\/backups\/(\d{1,15})$/],
  ["cover", /^\/devices\/(\d{1,15})\/cover$/],
  ["at", /^\/devices\/(\d{1,15})\/at$/],
  ["versions", /^\/devices\/(\d{1,15})\/versions$/],
  ["changes", /^\/backups\/(\d{1,15})\/changes$/],
  ["search", /^\/devices\/(\d{1,15})\/search$/],
  /** The boot stick, for a computer that no longer starts. */
  ["rescue", /^\/devices\/(\d{1,15})\/rescue$/],
  ["move", /^\/devices\/(\d{1,15})\/move$/],
  ["moved", /^\/devices\/(\d{1,15})\/moved$/],
] as const;

const isId = (said: string) => /^\d{1,15}$/.test(said);
const ids = (said: string | null) => (said ?? "").split(",").filter(isId).map(Number);

function runFilter(search: string | undefined): RunFilter {
  const values = new URLSearchParams(search);
  return {
    device: ids(values.get("device"))[0] ?? null,
    job: ids(values.get("job"))[0] ?? null,
    result: RUN_RESULTS.find((result) => result === values.get("result")) ?? null,
  };
}

export function parseRoute(address: string): Route {
  const [pathname = "", search] = address.split("?");
  if (pathname === "/") return { page: "overview" };
  if (pathname === "/runs") return { page: "runs", ...runFilter(search) };
  if (pathname === "/statistics") return { page: "statistics" };
  if (pathname === "/emergency") return { page: "emergency" };
  if (pathname === "/start") return { page: "start" };
  if (pathname === "/drill") return { page: "drill" };
  const [, settings, tab] = /^\/(settings)(?:\/([a-z]+))?$/.exec(pathname) ?? [];
  if (settings !== undefined) {
    const card = new URLSearchParams(search).get("card");
    const known = SETTINGS_TABS.find((one) => one === tab) ?? null;
    return tab !== undefined && known === null
      ? { page: "missing" }
      : { page: "settings", tab: known, card };
  }
  if (pathname === "/activity") return { page: "activity" };
  if (pathname === "/share") return { page: "share" };
  if (pathname === "/search") {
    return { page: "find", query: new URLSearchParams(search).get("q")?.trim() ?? "" };
  }
  for (const [page, pattern] of PATTERNS) {
    const found = pattern.exec(pathname)?.[1];
    if (found === undefined) continue;
    const id = Number(found);
    const values = new URLSearchParams(search);
    const path = values.get("path");
    switch (page) {
      case "new_job":
        return { page, id, paths: values.getAll("path") };
      case "snapshot":
        return { page, id, path, partition: ids(values.get("partition"))[0] ?? null };
      case "large":
      case "cover":
        return { page, id, path };
      case "versions":
      case "at":
        return path === null ? { page: "missing" } : { page, id, path };
      case "changes":
        return { page, id, since: ids(values.get("since"))[0] ?? null };
      case "search":
        return { page, id, query: values.get("q")?.trim() ?? "" };
      case "moved":
        return { page, id, jobs: ids(values.get("jobs")), restores: ids(values.get("restores")) };
      default:
        return { page, id };
    }
  }
  return { page: "missing" };
}

export function historyAddress({ device, job, result }: RunFilter) {
  const values = new URLSearchParams();
  // One by one: the filter may be a whole route, which names its page as well.
  for (const [name, value] of Object.entries({ device, job, result })) {
    if (value !== null) values.set(name, String(value));
  }
  return values.size === 0 ? "/runs" : `/runs?${values.toString()}`;
}

export const snapshotAddress = (id: number, path: string | null) =>
  `/backups/${String(id)}${path === null ? "" : `?${new URLSearchParams({ path }).toString()}`}`;

/** A folder in the image of a disk; without a path the top of the partition. */
export const imageAddress = (id: number, partition: number, path: string | null) =>
  `/backups/${String(id)}?${new URLSearchParams({
    partition: String(partition),
    ...(path !== null && { path }),
  }).toString()}`;

export const transferAddress = (job: number) => `/jobs/${String(job)}/transfer`;

/** A tab of the settings, or one card on it. */
export const settingsAddress = (tab: SettingsTab, card?: string) =>
  `/settings/${tab}${card === undefined ? "" : `?${new URLSearchParams({ card }).toString()}`}`;

/** How a computer is kept: its room on the server, its limits and its name. */
export const deviceSettingsAddress = (device: number) => `/devices/${String(device)}/settings`;

export const rescueAddress = (device: number) => `/devices/${String(device)}/rescue`;

export const largeAddress = (job: number, path: string | null) =>
  `/jobs/${String(job)}/large${path === null ? "" : `?${new URLSearchParams({ path }).toString()}`}`;

export const newJobAddress = (device: number, paths: string[]) =>
  `/devices/${String(device)}/new-job?${new URLSearchParams(
    paths.map((path) => ["path", path]),
  ).toString()}`;

export const coverAddress = (device: number, path: string | null = null) =>
  `/devices/${String(device)}/cover${
    path === null ? "" : `?${new URLSearchParams({ path }).toString()}`
  }`;

export const versionsAddress = (device: number, path: string) =>
  `/devices/${String(device)}/versions?${new URLSearchParams({ path }).toString()}`;

export const changesAddress = (id: number, since: number | null) =>
  `/backups/${String(id)}/changes${since === null ? "" : `?since=${String(since)}`}`;

export const searchAddress = (device: number, query: string) =>
  `/devices/${String(device)}/search${
    query === "" ? "" : `?${new URLSearchParams({ q: query }).toString()}`
  }`;

/** The same on every device. */
export const findAddress = (query: string) =>
  `/search${query === "" ? "" : `?${new URLSearchParams({ q: query }).toString()}`}`;

export const movedAddress = (device: number, jobs: number[], restores: number[]) =>
  `/devices/${String(device)}/moved?jobs=${jobs.join()}&restores=${restores.join()}`;

/** Where in the address bar the page stands. */
export interface Way {
  read: () => string;
  /** The link to a page. */
  show: (address: string) => string;
}

let way: Way = {
  read: () => location.pathname + location.search,
  show: (address) => address,
};

/** For a place without a server that answers every address, such as the demo. */
export function setWay(other: Way) {
  way = other;
}

/** A page as a whole address, for somebody who is not here. */
export const wholeAddress = (address: string) => new URL(way.show(address), location.href).href;

function subscribe(changed: () => void) {
  window.addEventListener("popstate", changed);
  return () => {
    window.removeEventListener("popstate", changed);
  };
}

export const useAddress = () => useSyncExternalStore(subscribe, () => way.read());

export function navigate(to: string, how: "push" | "replace" = "push") {
  if (how === "push") history.pushState(null, "", way.show(to));
  else history.replaceState(null, "", way.show(to));
  window.dispatchEvent(new PopStateEvent("popstate"));
}

interface LinkProps {
  to: string;
  className?: string;
  current?: boolean;
  title?: string | undefined;
  /** For a link that is only a sign. */
  label?: string;
  children: ReactNode;
}

export function Link({ to, className, current, title, label, children }: LinkProps) {
  return (
    <a
      href={way.show(to)}
      className={className}
      title={title}
      aria-label={label}
      aria-current={current ? "page" : undefined}
      onClick={(event) => {
        // A new tab or window stays the browser's business.
        if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey) return;
        event.preventDefault();
        navigate(to);
      }}
    >
      {children}
    </a>
  );
}
