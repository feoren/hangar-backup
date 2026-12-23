// The address bar says which page is shown, so back, reload and bookmarks work.

import { useSyncExternalStore, type ReactNode } from "react";

export type Route =
  | { page: "overview" | "runs" | "statistics" | "settings" | "missing" }
  | { page: "device" | "new_job" | "job" | "edit_job" | "run" | "restore"; id: number }
  | { page: "snapshot"; id: number; path: string | null }
  /** The earlier states of one file of a device. */
  | { page: "versions"; id: number; path: string };

const PATTERNS = [
  ["device", /^\/devices\/(\d{1,15})$/],
  ["new_job", /^\/devices\/(\d{1,15})\/new-job$/],
  ["job", /^\/jobs\/(\d{1,15})$/],
  ["edit_job", /^\/jobs\/(\d{1,15})\/edit$/],
  ["run", /^\/runs\/(\d{1,15})$/],
  ["restore", /^\/restores\/(\d{1,15})$/],
  ["snapshot", /^\/backups\/(\d{1,15})$/],
  ["versions", /^\/devices\/(\d{1,15})\/versions$/],
] as const;

export function parseRoute(address: string): Route {
  const [pathname = "", search] = address.split("?");
  if (pathname === "/") return { page: "overview" };
  if (pathname === "/runs") return { page: "runs" };
  if (pathname === "/statistics") return { page: "statistics" };
  if (pathname === "/settings") return { page: "settings" };
  for (const [page, pattern] of PATTERNS) {
    const found = pattern.exec(pathname)?.[1];
    if (found === undefined) continue;
    const id = Number(found);
    const path = new URLSearchParams(search).get("path");
    if (page === "snapshot") return { page, id, path };
    if (page !== "versions") return { page, id };
    return path === null ? { page: "missing" } : { page, id, path };
  }
  return { page: "missing" };
}

export const snapshotAddress = (id: number, path: string | null) =>
  `/backups/${String(id)}${path === null ? "" : `?${new URLSearchParams({ path }).toString()}`}`;

export const versionsAddress = (device: number, path: string) =>
  `/devices/${String(device)}/versions?${new URLSearchParams({ path }).toString()}`;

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
