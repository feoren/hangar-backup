// The answer to the one question this page is opened for: is everything backed up?

import type { Job, PastRun, Run, Schedule } from "./api";
import { ago, count } from "./format";
import type { Everything } from "./Overview";
import { Link } from "./router";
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

/** Whether somebody should look at a job: it has no backup, the last one went wrong or has gaps, or
 * one is missing for more than a day. */
export function needsLook(job: Job, latest: Run | undefined, nowMs: number): boolean {
  if (latest?.state !== "succeeded" || !latest.restorable) return true;
  if (!job.enabled) return false;
  const due = lastDue(job.schedules, nowMs - DAY_MS);
  return due !== null && latest.startedAt * 1000 < due;
}

type State = "good" | "running" | "look" | "none";

const MARKS: Record<State, string> = {
  good: "M7 16.5 13 22.5 25 9.5",
  running: "M16 21V7M9.5 13 16 6.5 22.5 13M8 26h16",
  look: "M16 7v11M16 24v.5",
  none: "M9 16h14",
};

const restorable = (run: Run | PastRun) => run.restorable;

export function Health({ jobs, overview, nowMs }: Everything) {
  // A job that runs right now is already being taken care of.
  const look = jobs.filter((job) => {
    if (overview.running.some((run) => run.jobId === job.id)) return false;
    const latest = overview.latest.find((run) => run.jobId === job.id);
    return needsLook(job, latest, nowMs);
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
  return (
    <section className="health" data-state={state}>
      <svg viewBox="0 0 32 32" width="44" height="44" aria-hidden="true">
        <path d={MARKS[state]} />
      </svg>
      <div>
        <p className="health-line">
          {state === "look"
            ? text("health.look", { count: count(look.length) })
            : text(`health.${state}`)}
        </p>
        {look.length > 0 && (
          <ul>
            {look.map(({ id, name }) => (
              <li key={id}>
                <Link to={`/jobs/${String(id)}`}>{name}</Link>
              </li>
            ))}
          </ul>
        )}
        {last > 0 && <p className="muted">{text("health.last", { when: ago(last, nowMs) })}</p>}
      </div>
    </section>
  );
}
