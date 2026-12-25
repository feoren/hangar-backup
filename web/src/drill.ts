// The emergency drill (docs/http-api.md, "The emergency drill"): once in a while somebody looks
// whether everything is at hand for the day it is needed.

import { get, send } from "./api";
import { list, number, object, oneOf, optional } from "./check";
import * as wire from "./wire";

export const DRILL_STEPS = wire.DrillStep;
export type DrillStep = (typeof DRILL_STEPS)[number];

export interface Drill {
  /** `null` for no reminder. */
  everyDays: number | null;
  lastAt: number | null;
  dueAt: number | null;
  /** Since the last finished one. */
  done: DrillStep[];
  /** Those of `done` that somebody passed over. */
  skipped: DrillStep[];
}

const drill = object<wire.DrillStatus, Drill>((value) => ({
  everyDays: value("every_days", optional(number)),
  lastAt: value("last_at", optional(number)),
  dueAt: value("due_at", optional(number)),
  done: value("done", list(oneOf(DRILL_STEPS))),
  skipped: value("skipped", list(oneOf(DRILL_STEPS))),
}));

export const fetchDrill = () => get("/drill", drill);

export const saveDrill = (everyDays: number | null) =>
  send("PUT", "/drill", { every_days: everyDays } satisfies wire.DrillSettings, drill);

/** `skipped` where there is none, such as a second copy: it counts as looked at. */
export const finishStep = (step: Exclude<DrillStep, "key">, skipped: boolean) =>
  send("POST", "/drill/steps", { step, skipped } satisfies wire.DrillDone, drill);

/** The key goes there once to be compared; it is kept nowhere. */
export const tryRecoveryKey = (key: string) =>
  send("POST", "/drill/key", { recovery_key: key } satisfies wire.DrillKey, drill);

/** Whether the last one still counts: no reminder has come since. */
export const isDrilled = ({ lastAt, dueAt }: Drill, nowMs: number) =>
  lastAt !== null && (dueAt === null || dueAt * 1000 > nowMs);
