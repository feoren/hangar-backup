// News of the server's own version (docs/http-api.md, "News of the server"). Only the server asks, and
// only once the admin turned it on.

import { get, send } from "./api";
import { flag, number, object, optional, text } from "./check";
import { REPOSITORY } from "./disks";
import { release } from "./format";
import type * as wire from "./wire";

export interface ServerNews {
  looks: boolean;
  checkedAt: number | null;
  failed: boolean;
  /** "0.5.0"; only one that is newer than this server. For the address and the command. */
  newer: string | null;
  /** The same with its build number where that is known, "0.5.0-1200": how a version is shown. */
  shown: string | null;
}

/** It stands in a line for a shell and in an address, so it is numbers or nothing. */
const versionOf = (said: string | null) => {
  const version = release(said ?? "");
  return /^\d{1,5}\.\d{1,5}\.\d{1,5}$/.test(version) ? version : null;
};

const news = object<wire.ServerUpdate, ServerNews>((value) => {
  const newer = versionOf(value("newer", optional(text)));
  const build = value("build", optional(number));
  return {
    looks: value("looks", flag),
    checkedAt: value("checked_at", optional(number)),
    failed: value("failed", flag),
    newer,
    shown: newer !== null && build !== null ? `${newer}-${String(build)}` : newer,
  };
});

export const fetchServerNews = () => get("/server-update", news);

/** Turned on, it looks right away, so the answer may take a few seconds. */
export const saveServerNews = (looks: boolean) =>
  send("PUT", "/server-update", { looks } satisfies wire.ServerUpdateSettings, news);

export const newsAddress = (version: string) => `${REPOSITORY}/releases/tag/v${version}`;

/** The line for the file `.env` beside docker-compose.yml. */
export const versionLine = (version: string) => `HANGAR_BACKUP_VERSION=${version}`;
export const UPDATE_COMMANDS = "docker compose pull\ndocker compose up -d";
