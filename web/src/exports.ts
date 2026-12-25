// A backup, or a folder of it, as one encrypted file to take along (docs/http-api.md, "A backup to
// take along"), and the line that opens it again without a server.

import { send, type Platform } from "./api";
import { object, text } from "./check";
import type * as wire from "./wire";

/** As in the protocol (`MIN_EXPORT_PASSWORD_CHARS`). */
export const MIN_EXPORT_PASSWORD_CHARS = 10;
/** As in the server (`MAX_PASSWORD_BYTES`), in UTF-8. */
export const MAX_EXPORT_PASSWORD_BYTES = 1000;

export interface ExportTicket {
  /** Good once, within a minute. */
  ticket: string;
  /** Of the file. */
  name: string;
}

/** `path` is a folder; `null` is everything. */
export const orderExport = (snapshot: number, path: string | null, password: string) =>
  send(
    "POST",
    `/snapshots/${String(snapshot)}/exports`,
    {
      path,
      password,
      offset_minutes: -new Date().getTimezoneOffset(),
    } satisfies wire.ExportRequest,
    object<wire.ExportTicket, ExportTicket>((value) => ({
      ticket: value("ticket", text),
      name: value("name", text),
    })),
  );

export const exportAddress = (ticket: string) => `/api/v1/exports/${encodeURIComponent(ticket)}`;

/** Where the program is once it is installed (docs/agent.md). */
const PROGRAMS: Record<Platform, string> = {
  windows: "C:\\Program Files\\Hangar Backup\\service\\hangar-backup-agent.exe",
  linux: "/usr/local/bin/hangar-backup-agent",
  macos: "/Library/Application Support/Hangar Backup/hangar-backup-agent",
};

/** As one word for a shell, whatever is in it: a name may come from a folder of somebody else. */
const inShell = (word: string) => `'${word.replaceAll("'", "'\\''")}'`;
/** PowerShell takes the curly quotes for the straight one as well. */
const inPowerShell = (word: string) => `'${word.replace(/['\u2018-\u201b]/g, "$&$&")}'`;

/** What a file name may not hold here: line ends would run what follows. */
// eslint-disable-next-line no-control-regex -- they are what it is about
const UNSEEN = /[\u0000-\u001f\u007f]/g;

/** Opens the file in the folder of the downloads; the ZIP comes to lie beside it. */
export function openLine(system: Platform, name: string): string {
  const file = name.replace(UNSEEN, "_");
  return system === "windows"
    ? `cd "$HOME\\Downloads"\n& ${inPowerShell(PROGRAMS.windows)} open-export ${inPowerShell(`.\\${file}`)} .`
    : `cd "$HOME/Downloads"\n${inShell(PROGRAMS[system])} open-export ${inShell(`./${file}`)} .`;
}
