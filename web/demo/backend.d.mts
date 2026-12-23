export interface Answered {
  status: number;
  body: unknown;
}

export interface BackendOptions {
  /** Seconds since 1970. */
  clock: () => number;
  /** How far the clock of the reader is from UTC. */
  offsetMinutes?: number;
  version: string;
  /** Whether a backup looks wrong at the start. */
  alarms?: boolean;
}

export interface Backend {
  /** `undefined` for a request the invented server does not know. */
  answer: (method: string, address: URL, body: unknown) => Answered | undefined;
  opened: number;
}

export function createBackend(options: BackendOptions): Backend;
