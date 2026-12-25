// The answer to the one question this page is opened for: is everything backed up?

import type { Device, Job, PastRun, Run, Schedule } from "./api";
import { ago } from "./format";
import type { Everything } from "./Overview";
import { quotaLevel } from "./Quota";
import { useRights } from "./rights";
import { Link } from "./router";
import { shownState } from "./RunParts";
import { cardAddress } from "./settingsCards";
import { text } from "./text";

const DAY_MS = 86_400_000;
/** The server stops backing up when less than this is free on its disk. */
const DISK_RESERVE = 1024 ** 3;

/** The last time before `beforeMs` that a schedule names, by this clock. */
function lastDue(schedules: Schedule[], beforeMs: number): number | null {
  const before = new Date(beforeMs);
  const [year, month] = [before.getFullYear(), before.getMonth()];
  for (let back = 0; back <= 7; back += 1) {
    const day = before.getDate() - back;
    // Sunday is 0 here and 6 in a schedule.
    const weekday = (new Date(year, month, day).getDay() + 6) % 7;
    const times = schedules
      .filter(({ weekdays }) => weekdays.includes(weekday))
      .map(({ minute }) => new Date(year, month, day, 0, minute).getTime())
      .filter((time) => time < beforeMs);
    if (times.length > 0) return Math.max(...times);
  }
  return null;
}

/** Why somebody should look at a job. */
export type Reason =
  | "never"
  | "failed"
  | "unfinished"
  | "gaps"
  /** Every file is in it, but the script after it failed. */
  | "noted"
  | "removed"
  | "late"
  /** The same, and because its computer is paused. */
  | "paused"
  /** It failed, and its computer has no room left under its limit. */
  | "quota"
  | "held"
  /** The check of the store found one of its backups damaged. */
  | "damaged"
  /** Files did not come back right in the last trial. */
  | "trial";

/** What is wrong with a job: it has no backup, the last one went wrong or has gaps, or one is
 * missing for more than a day. `null` when nothing is. `found` is what was found wrong with backups
 * that ended well. */
export function lookReason(
  job: Job,
  latest: Run | undefined,
  nowMs: number,
  found: "damaged" | "trial" | null = null,
): Reason | null {
  if (job.held === "restore_failed") return "held";
  // Its files are still on their way to the new computer.
  if (job.held === "restoring") return null;
  if (found !== null) return found;
  if (latest === undefined) return "never";
  const shown = shownState(latest);
  if (shown === "warnings") return "gaps";
  if (shown === "failed" || shown === "removed" || shown === "noted") return shown;
  if (shown !== "succeeded" && shown !== "postponed") return "unfinished";
  if (!job.enabled) return null;
  const due = lastDue(job.schedules, nowMs - DAY_MS);
  return due !== null && latest.startedAt * 1000 < due ? "late" : null;
}

export const needsLook = (job: Job, latest: Run | undefined, nowMs: number) =>
  lookReason(job, latest, nowMs) !== null;

/** What about the computer lies behind it. */
function explained(reason: Reason, device: Device | undefined): Reason {
  if (reason === "late" && device?.pause) return "paused";
  if (reason === "failed" && quotaLevel(device?.quota ?? null) === "full") return "quota";
  return reason;
}

type State = "good" | "running" | "look" | "none";

const MARKS: Record<State, string> = {
  good: "M7 16.5 13 22.5 25 9.5",
  running: "M16 21V7M9.5 13 16 6.5 22.5 13M8 26h16",
  look: "M16 7v11M16 24v.5",
  none: "M9 16h14",
};

const restorable = (run: Run | PastRun) => run.restorable;

export function Health({ jobs, devices, overview, damage, untrusted, nowMs }: Everything) {
  const known = [...overview.latest, ...overview.history];
  const damaged = new Set(known.filter((run) => run.damaged).map(({ jobId }) => jobId));
  const foundIn = (id: number) =>
    damaged.has(id) ? "damaged" : untrusted.has(id) ? "trial" : null;
  const { manage } = useRights();
  const look = jobs.flatMap((job) => {
    const found = foundIn(job.id);
    // A job that runs right now is already being taken care of; damage stays until it is healed.
    if (found === null && overview.running.some((run) => run.jobId === job.id)) return [];
    const latest = overview.latest.find((run) => run.jobId === job.id);
    const reason = lookReason(job, latest, nowMs, found);
    const device = devices.find(({ id }) => id === job.deviceId);
    // Nobody expects a backup of a computer that was detached.
    if (device?.detached && found === null) return [];
    if (reason === null) return [];
    // Its own page says what is missing and what to do about it.
    const said = reason === "gaps" || reason === "failed" || reason === "unfinished";
    const run = said ? latest?.id : undefined;
    return [{ job, reason: explained(reason, device), run }];
  });
  const state: State =
    jobs.length === 0
      ? "none"
      : look.length > 0 || damage.parts > 0
        ? "look"
        : overview.running.some((run) => !run.held)
          ? "running"
          : "good";
  const backups = known.filter(restorable);
  const last = Math.max(0, ...backups.map(({ startedAt }) => startedAt));
  // The name of the computer only helps when there is more than one.
  const several = devices.length > 1;
  const paused = devices.filter((device) => device.pause !== null);
  return (
    <section className="health" data-state={state} aria-labelledby="health-line">
      <svg viewBox="0 0 32 32" width="44" height="44" aria-hidden="true">
        <path d={MARKS[state]} />
      </svg>
      <div className="health-text">
        <h2 id="health-line" className="health-line">
          {state !== "look"
            ? text(`health.${state}`)
            : look.length > 0
              ? text("health.look", { count: look.length })
              : text("notices.event.store_damaged")}
        </h2>
        {last > 0 && <p className="muted">{text("health.last", { when: ago(last, nowMs) })}</p>}
        {paused.length > 0 && (
          <p className="muted">
            {text("health.paused", { names: paused.map(({ name }) => name).join(", ") })}
          </p>
        )}
        {manage && overview.freeBytes !== null && overview.freeBytes < DISK_RESERVE && (
          <p role="alert">{text("health.disk_full")}</p>
        )}
        {damage.parts > 0 && (
          <p>
            {look.length > 0 && `${text("notices.event.store_damaged")}. `}
            {text("check.damaged.next")}{" "}
            <Link to={cardAddress("check")}>{text("nav.settings")}</Link>
          </p>
        )}
        {manage && state === "none" && devices.length > 0 && (
          <p className="muted">{text("health.none.next")}</p>
        )}
        {look.length > 0 && (
          <ul className="look">
            {look.map(({ job, reason, run }) => (
              <li key={job.id}>
                <Link to={`/jobs/${String(job.id)}`}>
                  <strong>{job.name}</strong>
                </Link>
                {several && (
                  <small>{devices.find(({ id }) => id === job.deviceId)?.name ?? ""}</small>
                )}
                {run === undefined ? (
                  <span>{text(`health.why.${reason}`)}</span>
                ) : (
                  <Link to={`/runs/${String(run)}`} className="look-at">
                    {text(`health.why.${reason}`)}
                  </Link>
                )}
              </li>
            ))}
          </ul>
        )}
      </div>
    </section>
  );
}
