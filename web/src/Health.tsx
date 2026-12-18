// The answer to the one question this page is opened for: is everything backed up?

import type { Job, PastRun, Run, Schedule } from "./api";
import { ago, count } from "./format";
import type { Everything } from "./Overview";
import { Link } from "./router";
import { shownState } from "./RunParts";
import { text } from "./text";

const DAY_MS = 86_400_000;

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
export type Reason = "never" | "failed" | "unfinished" | "gaps" | "removed" | "late";

/** What is wrong with a job: it has no backup, the last one went wrong or has gaps, or one is
 * missing for more than a day. `null` when nothing is. */
export function lookReason(job: Job, latest: Run | undefined, nowMs: number): Reason | null {
  if (latest === undefined) return "never";
  const shown = shownState(latest);
  if (shown === "warnings") return "gaps";
  if (shown === "failed" || shown === "removed") return shown;
  if (shown !== "succeeded") return "unfinished";
  if (!job.enabled) return null;
  const due = lastDue(job.schedules, nowMs - DAY_MS);
  return due !== null && latest.startedAt * 1000 < due ? "late" : null;
}

export const needsLook = (job: Job, latest: Run | undefined, nowMs: number) =>
  lookReason(job, latest, nowMs) !== null;

type State = "good" | "running" | "look" | "none";

const MARKS: Record<State, string> = {
  good: "M7 16.5 13 22.5 25 9.5",
  running: "M16 21V7M9.5 13 16 6.5 22.5 13M8 26h16",
  look: "M16 7v11M16 24v.5",
  none: "M9 16h14",
};

const restorable = (run: Run | PastRun) => run.restorable;

export function Health({ jobs, devices, overview, nowMs }: Everything) {
  // A job that runs right now is already being taken care of.
  const look = jobs.flatMap((job) => {
    if (overview.running.some((run) => run.jobId === job.id)) return [];
    const latest = overview.latest.find((run) => run.jobId === job.id);
    const reason = lookReason(job, latest, nowMs);
    return reason === null ? [] : [{ job, reason }];
  });
  const state: State =
    jobs.length === 0
      ? "none"
      : look.length > 0
        ? "look"
        : overview.running.length > 0
          ? "running"
          : "good";
  const backups = [...overview.latest, ...overview.history].filter(restorable);
  const last = Math.max(0, ...backups.map(({ startedAt }) => startedAt));
  // The name of the computer only helps when there is more than one.
  const several = devices.length > 1;
  return (
    <section className="health" data-state={state} aria-labelledby="health-line">
      <svg viewBox="0 0 32 32" width="44" height="44" aria-hidden="true">
        <path d={MARKS[state]} />
      </svg>
      <div className="health-text">
        <h2 id="health-line" className="health-line">
          {state === "look"
            ? text("health.look", { count: count(look.length) })
            : text(`health.${state}`)}
        </h2>
        {last > 0 && <p className="muted">{text("health.last", { when: ago(last, nowMs) })}</p>}
        {state === "none" && devices.length > 0 && (
          <p className="muted">{text("health.none.next")}</p>
        )}
        {look.length > 0 && (
          <ul className="look">
            {look.map(({ job, reason }) => (
              <li key={job.id}>
                <Link to={`/jobs/${String(job.id)}`}>
                  <strong>{job.name}</strong>
                  {several && (
                    <small> {devices.find(({ id }) => id === job.deviceId)?.name ?? ""}</small>
                  )}
                </Link>
                <span>{text(`health.why.${reason}`)}</span>
              </li>
            ))}
          </ul>
        )}
      </div>
    </section>
  );
}
