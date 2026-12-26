// What to do about a backup that failed or misses files, right where it says so: leave something
// out for good, or try once more. What a sentence of `reasons/` already asks for is not repeated.

import { useCallback, useState, type ReactNode } from "react";

import {
  fetchJobs,
  fetchOverview,
  type Answer,
  type Device,
  type Job,
  type Overview,
  type RunDetails,
  type Warning,
} from "./api";
import { isInJob, leftOut, samePattern } from "./exclude";
import { StartButton } from "./JobRow";
import { setLeftOut } from "./LargePage";
import { REFRESH_MS } from "./Overview";
import { lastName, parentOf, shownPath } from "./paths";
import { useRights } from "./rights";
import { deviceSettingsAddress, Link } from "./router";
import { Warnings } from "./RunParts";
import { patternFor } from "./suggestions";
import { text } from "./text";
import { Done, ErrorText, useSending } from "./ui";
import { useLoaded } from "./useLoaded";

/** What stays as it is unless somebody does something: leaving it out ends the warning. */
const LASTING: ReadonlySet<string> = new Set([
  "file_in_use",
  "file_unreadable",
  "file_too_large",
  "file_in_cloud",
  "link_not_followed",
  "name_reserved",
]);
/** Of these the agent does not say whether it is a file or a folder with everything in it. */
const MAY_BE_FOLDER: ReadonlySet<string> = new Set([
  "file_unreadable",
  "link_not_followed",
  "name_reserved",
]);
/** What another backup may bring, once a program is closed or a drive is back. */
const PASSING: ReadonlySet<string> = new Set([
  "file_in_use",
  "file_unreadable",
  "file_gone",
  "folder_changed",
  "drive_missing",
  "drive_removed",
  "path_missing",
  "path_empty",
]);
/** What only a change of the job helps against. */
const IN_JOB: ReadonlySet<string> = new Set([
  "path_excluded",
  "path_is_link",
  "path_missing",
  "drive_moved",
  "pattern_unusable",
]);
/** A new try ends the same way, or begins by itself. */
const NO_USE: ReadonlySet<string> = new Set([
  "paused",
  "agent_stopped",
  "quota",
  "quota_reached",
  "hooks_unusable",
  "drive_moved",
  "pattern_unusable",
]);
const FULL: ReadonlySet<string> = new Set(["quota", "quota_reached"]);

/**
 * Whether one pattern leaves out this path and nothing else: a whole path below what the job is
 * about. A name alone would hit at any depth, and a path the agent could not write down
 * faithfully would hit nothing, though it looked left out.
 */
export function canLeaveOut({ path, reason }: Warning, job: Job, device: Device): boolean {
  return (
    reason !== undefined &&
    LASTING.has(reason.code) &&
    !job.image &&
    !path.includes("\uFFFD") &&
    parentOf(path) !== null &&
    patternFor(path) !== null &&
    isInJob(path, job, device.platform) &&
    !job.paths.some((top) => samePattern(top, path, device.platform))
  );
}

interface Now {
  job: Job | null;
  overview: Overview;
}

async function fetchNow(id: number): Promise<Answer<Now>> {
  const [jobs, overview] = await Promise.all([fetchJobs(), fetchOverview()]);
  if (!jobs.ok) return jobs;
  if (!overview.ok) return overview;
  const job = jobs.value.find((known) => known.id === id) ?? null;
  return { ok: true, value: { job, overview: overview.value } };
}

interface GapsProps {
  run: RunDetails;
  device: Device;
  /** What stands below the warnings. */
  children?: ReactNode;
}

/** The warnings of a run, and for the admin what to do about them and about a failed run. */
export function Gaps(props: GapsProps) {
  const { manage } = useRights();
  const { run, device } = props;
  const failed = (run.state === "failed" && !run.postponed) || run.state === "cancelled";
  if (!manage || device.detached || (run.warnings.length === 0 && !failed)) {
    return <Problems {...props} />;
  }
  return <Fixing {...props} failed={failed} />;
}

interface ProblemsProps extends GapsProps {
  /** Before the warnings. */
  first?: ReactNode;
  action?: (warning: Warning) => ReactNode;
}

function Problems({ run, device, first, action, children }: ProblemsProps) {
  if (run.warnings.length === 0) return first ?? null;
  return (
    <section className="card gaps">
      <h2>{text("problems")}</h2>
      {first}
      <Warnings
        warnings={run.warnings}
        shown={(path) => shownPath(path, device.platform)}
        action={action}
      />
      {children}
    </section>
  );
}

function Fixing({ failed, ...props }: GapsProps & { failed: boolean }) {
  const { run, device } = props;
  const { jobId } = run;
  const load = useCallback(() => fetchNow(jobId), [jobId]);
  const { value: now, reload } = useLoaded(load, REFRESH_MS);
  const { sending, error, send } = useSending();
  const [news, setNews] = useState({ said: "", turn: 0 });
  // The job is gone or on another computer by now: what is wrong stays, but there is nothing to do.
  if (!now?.job || now.job.deviceId !== device.id) return <Problems {...props} />;
  const { job, overview } = now;
  const { platform } = device;

  const change = async (path: string, out: boolean) => {
    const answer = await send(() => setLeftOut(job.id, path, out, device));
    if (!answer?.ok) return;
    await reload();
    const name = shownPath(lastName(path), platform);
    const said = out
      ? text("large.left_out", { name })
      : answer.value === null
        ? text("large.taken_in", { name })
        : text(answer.value === "pattern" ? "large.pattern" : "large.above");
    setNews(({ turn }) => ({ said, turn: turn + 1 }));
  };

  /** What one line offers; it stays, as this backup misses it whatever the next one does. */
  const action = (warning: Warning) => {
    const { path, reason } = warning;
    if (reason === undefined) return null;
    if (IN_JOB.has(reason.code)) {
      return (
        <Link to={`/jobs/${String(job.id)}/edit`} className="button quiet">
          {text("job.edit")}
        </Link>
      );
    }
    if (!LASTING.has(reason.code)) return null;
    const out = isInJob(path, job, platform) ? leftOut(path, job, platform) : null;
    if (out === "above") return <small>{text("large.above")}</small>;
    if (out === "pattern") return <small>{text("large.pattern")}</small>;
    if (!canLeaveOut(warning, job, device)) {
      return patternFor(path) === null && !job.image ? <small>{text("large.sign")}</small> : null;
    }
    const name = shownPath(lastName(path), platform);
    return (
      <>
        {out === "itself" && <small>{text("large.out")}</small>}
        <button
          type="button"
          className="quiet"
          aria-disabled={sending}
          aria-label={text(out === null ? "large.leave_out.named" : "large.take_in.named", {
            name,
          })}
          onClick={() => void change(path, out === null)}
        >
          {text(out === null ? "large.leave_out" : "large.take_in")}
        </button>
      </>
    );
  };

  const stays = ({ path }: Warning) => leftOut(path, job, platform) === null;
  const helps = failed
    ? !NO_USE.has(run.reason?.code ?? "")
    : run.warnings.some((one) => PASSING.has(one.reason?.code ?? "") && stays(one));
  const code = failed ? (run.reason?.code ?? "") : "";
  const folders = run.warnings.some(
    (one) => MAY_BE_FOLDER.has(one.reason?.code ?? "") && canLeaveOut(one, job, device),
  );
  return (
    <Problems
      {...props}
      action={action}
      first={
        <>
          {FULL.has(code) && (
            <Link to={deviceSettingsAddress(device.id)} className="button quiet gaps-way">
              {text("gaps.device")}
            </Link>
          )}
          {IN_JOB.has(code) && (
            <Link to={`/jobs/${String(job.id)}/edit`} className="button quiet gaps-way">
              {text("job.edit")}
            </Link>
          )}
          {helps && (
            <Again
              {...{ run, device, job, overview, reload }}
              says={failed ? null : text("gaps.again.text")}
            />
          )}
          {folders && <p className="muted">{text("gaps.folder")}</p>}
          {news.turn > 0 && <Done key={news.turn}>{news.said}</Done>}
          <div role="alert">
            <ErrorText error={error} />
          </div>
        </>
      }
    />
  );
}

interface AgainProps extends Now {
  run: RunDetails;
  device: Device;
  job: Job;
  says: string | null;
  reload: () => Promise<void>;
}

/** One more backup, unless there is a newer one already. */
function Again({ run, device, job, overview, says, reload }: AgainProps) {
  const running = overview.running.find(({ jobId }) => jobId === job.id);
  const latest = overview.latest.find(({ jobId }) => jobId === job.id);
  const next = running ?? (latest && latest.id !== run.id ? latest : undefined);
  if (next) {
    return (
      <p role="status">
        {text(running ? "gaps.running" : "gaps.newer")}{" "}
        <Link to={`/runs/${String(next.id)}`}>{text("run.details")}</Link>
      </p>
    );
  }
  return (
    <div className="gaps-again">
      {says !== null && <p>{says}</p>}
      <StartButton
        job={job}
        device={device}
        waiting={overview.waiting.find(({ jobId }) => jobId === job.id) ?? null}
        busy={overview.running.some(({ deviceId }) => deviceId === device.id)}
        hasBackup={latest !== undefined}
        reload={reload}
        label={text("gaps.again")}
      />
    </div>
  );
}
