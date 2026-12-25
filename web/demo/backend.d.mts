export interface Answered {
  status: number;
  body: unknown;
  /** What a preview sends instead: its type and, of a text, what is in it. */
  file?: { type: string; text?: string };
  /** Of the answer to a HEAD, which has no body. */
  headers?: Record<string, string>;
}

export interface BackendOptions {
  /** Seconds since 1970. */
  clock: () => number;
  /** How far the clock of the reader is from UTC. */
  offsetMinutes?: number;
  version: string;
  /** Whether a backup looks wrong at the start. */
  alarms?: boolean;
  /** The ids of the backups the last check found damaged. */
  damaged?: number[];
  /** Whether there are users beside the admin. */
  members?: boolean;
  /** The name of the one who is signed in; the admin without it. */
  as?: string;
  /** Whether the first computer backs up a whole disk, too. */
  disks?: boolean;
  /** Whether the computers have groups, signs and colors. */
  groups?: boolean;
  /** A server that was just set up: no computer until the first invite, no job, no backup. */
  fresh?: boolean;
  /** Whether a long backup of the first job is on its way. */
  live?: boolean;
  /** How long a backup takes. */
  runSeconds?: number;
  /** The lock period at the start; it is off without one. */
  lockDays?: number;
  /** The name passkeys belong to; `null` for a server without one. */
  host?: string | null;
  /** Whether a folder of a job is suddenly empty at the start. */
  concerns?: boolean;
  /** The version of a newer server; without one there is none. */
  newer?: string | null;
  /** What of the emergency drill is different at the start, times in seconds since 1970. */
  drill?: { every_days?: number | null; last_at?: number | null; done?: string[] };
}

export interface Backend {
  /** `undefined` for a request the invented server does not know. */
  answer: (method: string, address: URL, body: unknown) => Answered | undefined;
  opened: number;
}

export function createBackend(options: BackendOptions): Backend;
