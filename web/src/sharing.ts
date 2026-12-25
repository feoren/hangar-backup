// A file of a backup, shared by a link (docs/http-api.md, "Shares"). Whoever has the link needs no
// account. Its token stands behind the `#`, which is sent to no server; it is taken out of the
// address bar at once and lives only here.

import { useSyncExternalStore } from "react";

import { get, nothing, send } from "./api";
import { list, number, object, optional, text } from "./check";
import { wholeAddress } from "./router";

// What the server sends and takes.

interface WireNewShare {
  id: number;
  token: string;
  expires_ms: number;
}

interface WireShareRequest {
  path: string;
  valid_hours: number;
  max_downloads: number | null;
}

interface WireShare {
  id: number;
  snapshot_id: number;
  device_name: string;
  job_name: string;
  path: string;
  size: number;
  created_ms: number;
  expires_ms: number;
  downloads: number;
  max_downloads: number | null;
}

interface WireSharedFile {
  name: string;
  size: number;
  expires_ms: number;
  downloads_left: number | null;
}

// For the admin

export interface Share {
  id: number;
  snapshotId: number;
  deviceName: string;
  jobName: string;
  path: string;
  size: number;
  expiresMs: number;
  downloads: number;
  /** `null` for as often as somebody likes. */
  maxDownloads: number | null;
}

/** The token is answered just once. It belongs into the link and nowhere else. */
export interface NewShare {
  token: string;
  expiresMs: number;
}

export const shareFile = (snapshot: number, path: string, days: number, once: boolean) =>
  send(
    "POST",
    `/snapshots/${String(snapshot)}/shares`,
    { path, valid_hours: days * 24, max_downloads: once ? 1 : null } satisfies WireShareRequest,
    object<WireNewShare, NewShare>((value) => ({
      token: value("token", text),
      expiresMs: value("expires_ms", number),
    })),
  );

/** Only those that still work. */
export const fetchShares = () =>
  get(
    "/shares",
    list(
      object<WireShare, Share>((value) => ({
        id: value("id", number),
        snapshotId: value("snapshot_id", number),
        deviceName: value("device_name", text),
        jobName: value("job_name", text),
        path: value("path", text),
        size: value("size", number),
        expiresMs: value("expires_ms", number),
        downloads: value("downloads", number),
        maxDownloads: value("max_downloads", optional(number)),
      })),
    ),
  );

export const endShare = (id: number) => send("DELETE", `/shares/${String(id)}`, {}, nothing);

// For whoever has the link

export interface SharedFile {
  name: string;
  size: number;
  expiresMs: number;
  /** `null` for as often as somebody likes. */
  downloadsLeft: number | null;
}

/** The token goes in the body: an address would stand in logs and in the history. */
export const fetchShared = (token: string) =>
  send(
    "POST",
    "/share",
    { token },
    object<WireSharedFile, SharedFile>((value) => ({
      name: value("name", text),
      size: value("size", number),
      expiresMs: value("expires_ms", number),
      downloadsLeft: value("downloads_left", optional(number)),
    })),
  );

/** Takes a form with the field `token` and sends the file. */
export const SHARED_DOWNLOAD = "/api/v1/share/download";

/** The link that `useShareToken` reads. */
export const shareAddress = (token: string) => `${wholeAddress("/share")}#${token}`;

/** Where the pages stand behind the `#` themselves, the token is behind a second one. */
function tokenIn({ pathname, hash }: Location): string | undefined {
  const behind = /^#\/share#(.+)$/.exec(hash)?.[1];
  return behind ?? (pathname === "/share" ? /^#([^/].*)$/.exec(hash)?.[1] : undefined);
}

let token: string | null = null;
const listeners = new Set<() => void>();

function take() {
  const found = tokenIn(location);
  if (found === undefined) return;
  // Not back in the history either: the address with the token is replaced.
  const rest = location.hash.slice(0, -(found.length + 1));
  history.replaceState(null, "", location.pathname + location.search + rest);
  token = found;
  for (const changed of listeners) changed();
}

take();

function subscribe(changed: () => void) {
  listeners.add(changed);
  window.addEventListener("hashchange", take);
  take();
  return () => {
    listeners.delete(changed);
    window.removeEventListener("hashchange", take);
  };
}

/** The token somebody came with, or `null`, as after loading the page again. */
export const useShareToken = () => useSyncExternalStore(subscribe, () => token);
