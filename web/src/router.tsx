// The address bar says which page is shown, so back, reload and bookmarks work.

import { useSyncExternalStore, type ReactNode } from "react";

export type Route =
  | { page: "overview" | "runs" | "settings" | "missing" }
  | { page: "device" | "new_job" | "job" | "edit_job" | "run" | "restore"; id: number }
  | { page: "snapshot"; id: number; path: string | null };

const PATTERNS = [
  ["device", /^\/devices\/(\d{1,15})$/],
  ["new_job", /^\/devices\/(\d{1,15})\/new-job$/],
  ["job", /^\/jobs\/(\d{1,15})$/],
  ["edit_job", /^\/jobs\/(\d{1,15})\/edit$/],
  ["run", /^\/runs\/(\d{1,15})$/],
  ["restore", /^\/restores\/(\d{1,15})$/],
  ["snapshot", /^\/backups\/(\d{1,15})$/],
] as const;

export function parseRoute(address: string): Route {
  const [pathname = "", search] = address.split("?");
  if (pathname === "/") return { page: "overview" };
  if (pathname === "/runs") return { page: "runs" };
  if (pathname === "/settings") return { page: "settings" };
  for (const [page, pattern] of PATTERNS) {
    const found = pattern.exec(pathname)?.[1];
    if (found === undefined) continue;
    const id = Number(found);
    return page === "snapshot"
      ? { page, id, path: new URLSearchParams(search).get("path") }
      : { page, id };
  }
  return { page: "missing" };
}

export const snapshotAddress = (id: number, path: string | null) =>
  `/backups/${String(id)}${path === null ? "" : `?${new URLSearchParams({ path }).toString()}`}`;

function subscribe(changed: () => void) {
  window.addEventListener("popstate", changed);
  return () => {
    window.removeEventListener("popstate", changed);
  };
}

export const useAddress = () =>
  useSyncExternalStore(subscribe, () => location.pathname + location.search);

export function navigate(to: string, how: "push" | "replace" = "push") {
  if (how === "push") history.pushState(null, "", to);
  else history.replaceState(null, "", to);
  window.dispatchEvent(new PopStateEvent("popstate"));
}

interface LinkProps {
  to: string;
  className?: string;
  current?: boolean;
  title?: string;
  children: ReactNode;
}

export function Link({ to, className, current, title, children }: LinkProps) {
  return (
    <a
      href={to}
      className={className}
      title={title}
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
