import { useCallback, useState } from "react";

import {
  fetchDevices,
  fetchRestores,
  fetchRun,
  fetchRuns,
  removeJob,
  removeSnapshot,
  RUNS_PER_PAGE,
  type Answer,
  type ErrorCode,
  type Platform,
  type Restore,
  type Run,
  type RunDetails,
} from "./api";
import { serverNow } from "./calendar";
import { byDay, clock, dayName, moment } from "./days";
import { FileIcon } from "./FileIcon";
import { bytes, count, dateTime, duration } from "./format";
import { JobRow, Progress } from "./JobRow";
import { fetchEverything, REFRESH_MS } from "./Overview";
import { plain, shownPath } from "./paths";
import { Link, navigate, snapshotAddress } from "./router";
import { RunFacts, shownState, StateMark, Warnings } from "./RunParts";
import { ScheduleText } from "./Schedule";
import { text } from "./text";
import { Confirm, ErrorText, PageTitle, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

export function History() {
  return (
    <>
      <PageTitle title={text("nav.runs")} />
      <Restores />
      <h2 className="runs-title">{text("backups")}</h2>
      <RunList job={null} />
    </>
  );
}

async function fetchRestoresNow(): Promise<Answer<{ restores: Restore[]; nowMs: number }>> {
  const restores = await fetchRestores();
  return restores.ok
    ? { ok: true, value: { restores: restores.value, nowMs: serverNow() } }
    : restores;
}

/** The way back to a restore for whoever has left its page. */
function Restores() {
  const { value: loaded } = useLoaded(fetchRestoresNow, REFRESH_MS);
  if (!loaded || loaded.restores.length === 0) return null;
  const { restores: value, nowMs } = loaded;
  return (
    <section className="day">
      <h2>{text("restores")}</h2>
      <ul className="card rows restores">
        {value.map((restore) => (
          <li key={restore.id} className="row">
            <span className="row-time">
              <Link to={`/restores/${String(restore.id)}`}>
                {moment(restore.orderedAt * 1000, nowMs)}
              </Link>
            </span>
            <span className="row-what">
              {text("restore.source", {
                job: restore.jobName,
                when: dateTime(restore.snapshotAt * 1000),
              })}
              <small>{text("restore.on", { device: restore.deviceName })}</small>
            </span>
            <span className="row-state">
              {restore.state === "running" ? (
                <StateMark state="running" label={text("restore.open")} />
              ) : (
                <StateMark state={restore.state} />
              )}
              {restore.kept > 0 && (
                <small>
                  {text("restore.kept")}: {count(restore.kept)}
                </small>
              )}
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** With the time of the answer, which says what "today" is. */
async function fetchRunsNow(job: number | null): Promise<Answer<{ runs: Run[]; nowMs: number }>> {
  const runs = await fetchRuns({ job, before: null });
  return runs.ok ? { ok: true, value: { runs: runs.value, nowMs: serverNow() } } : runs;
}

/** The newest runs stay current; older ones are added on request. One group for each day, as
 * somebody looks for a backup: "the one from yesterday". */
function RunList({ job }: { job: number | null }) {
  const load = useCallback(() => fetchRunsNow(job), [job]);
  const { value: loaded, error } = useLoaded(load, REFRESH_MS);
  const [older, setOlder] = useState<Run[]>([]);
  const [end, setEnd] = useState(false);
  const [moreError, setMoreError] = useState<ErrorCode | null>(null);
  if (!loaded) return <Waiting error={error} />;
  const { runs: value, nowMs } = loaded;
  const last = value.at(-1);
  // New runs push others off the first page; none may show up twice.
  const runs = [...value, ...older.filter((run) => !last || run.id < last.id)];
  if (runs.length === 0) return <p className="empty">{text("runs.none")}</p>;

  const loadMore = async () => {
    const answer = await fetchRuns({ job, before: runs.at(-1)?.id ?? null });
    setMoreError(answer.ok ? null : answer.error);
    if (!answer.ok) return;
    // With everything shown so far, so nothing falls between the first page and the next.
    setOlder([...runs, ...answer.value]);
    setEnd(answer.value.length < RUNS_PER_PAGE);
  };
  return (
    <>
      {error && <Waiting error={error} />}
      {byDay(runs, (run) => run.startedAt * 1000).map(({ startMs, items }) => (
        <section key={startMs} className="day">
          <h3>{dayName(startMs, nowMs)}</h3>
          <ul className="card rows">
            {items.map((run) => (
              <RunRow key={run.id} run={run} withJob={job === null} />
            ))}
          </ul>
        </section>
      ))}
      <ErrorText error={moreError} />
      {!end && runs.length >= RUNS_PER_PAGE && (
        <button type="button" className="quiet" onClick={() => void loadMore()}>
          {text("more")}
        </button>
      )}
    </>
  );
}

/** What kind of backup a run made; an image is always read whole, so it names itself instead. */
const kindOf = (run: Run) => text(run.image ? "image" : `kind.${run.kind}`);

/** Where a backup that restores leads: into its files, or for an image to writing it back. */
const openKey = (run: Run) => (run.image ? "image.restore" : "browse.open");

function RunRow({ run, withJob }: { run: Run; withJob: boolean }) {
  const state = shownState(run);
  const time = clock(run.startedAt * 1000);
  return (
    <li className="row">
      <span className="row-time">
        <Link to={`/runs/${String(run.id)}`} title={text("run.details")}>
          {time}
          <span className="unseen">, {text("run.details")}</span>
        </Link>
      </span>
      <span className="row-what">
        {withJob ? run.jobName : kindOf(run)}
        <small>
          {withJob && `${run.deviceName}, ${kindOf(run)}, `}
          {bytes(run.stats.bytes)}
        </small>
      </span>
      <span className="row-state">
        <StateMark state={state} />
      </span>
      <span className="row-action">
        {run.restorable && (
          <Link to={snapshotAddress(run.id, null)} className="button quiet">
            <FileIcon name="restore" />
            {text(openKey(run))}
          </Link>
        )}
      </span>
    </li>
  );
}

export function JobPage({ id }: { id: number }) {
  const { value, error, reload } = useLoaded(fetchEverything, REFRESH_MS);
  const [removing, setRemoving] = useState(false);
  if (!value) return <Waiting error={error} />;
  const job = value.jobs.find((known) => known.id === id);
  const device = value.devices.find((known) => known.id === job?.deviceId);
  if (!job || !device) return <Waiting error="not_found" />;
  return (
    <>
      <PageTitle title={job.name}>
        <Link to={`/jobs/${String(id)}/edit`} className="button quiet">
          {text("edit")}
        </Link>
        <button
          type="button"
          className="quiet"
          onClick={() => {
            setRemoving(true);
          }}
        >
          {text("remove")}
        </button>
      </PageTitle>
      <p>
        <Link to={`/devices/${String(device.id)}`}>{device.name}</Link>
      </p>
      {error && <Waiting error={error} />}
      <div className="card job-facts">
        {job.image ? (
          <p>
            {text("image")}: <code>{plain(job.image.source)}</code>
          </p>
        ) : (
          <ul>
            {job.paths.map((path) => (
              <li key={path}>
                <code>{shownPath(path, device.platform)}</code>
              </li>
            ))}
          </ul>
        )}
        <ul className="jobs">
          <JobRow job={job} device={device} all={value} reload={reload} alone />
        </ul>
        <h2>{text("schedule")}</h2>
        <ScheduleText job={job} />
        <p className="muted">{text(job.image ? "image.hint" : "kind.hint")}</p>
      </div>
      <h2>{text("nav.runs")}</h2>
      <RunList job={id} />
      {removing && (
        <Confirm
          title={text("job.remove", { name: job.name })}
          action={text("remove")}
          request={() => removeJob(id)}
          done={() => {
            navigate(`/devices/${String(device.id)}`, "replace");
          }}
          close={() => {
            setRemoving(false);
          }}
        >
          {text("job.remove.lost")}
        </Confirm>
      )}
    </>
  );
}

interface RunAndPlatform {
  run: RunDetails;
  platform: Platform;
}

async function fetchRunAndPlatform(id: number): Promise<Answer<RunAndPlatform>> {
  const [run, devices] = await Promise.all([fetchRun(id), fetchDevices()]);
  if (!run.ok) return run;
  if (!devices.ok) return devices;
  const device = devices.value.find((known) => known.id === run.value.deviceId);
  return device
    ? { ok: true, value: { run: run.value, platform: device.platform } }
    : { ok: false, error: "not_found" };
}

export function RunPage({ id }: { id: number }) {
  const load = useCallback(() => fetchRunAndPlatform(id), [id]);
  const { value, error, reload } = useLoaded(load, REFRESH_MS);
  const [removing, setRemoving] = useState(false);
  if (!value) return <Waiting error={error} />;
  const { run, platform } = value;
  const unnamed = run.stats.filesSkipped - run.warnings.length;
  return (
    <>
      <PageTitle title={text("run.title", { job: run.jobName })}>
        {run.restorable && (
          <>
            <button
              type="button"
              className="quiet"
              onClick={() => {
                setRemoving(true);
              }}
            >
              {text("backup.remove")}
            </button>
            <Link to={snapshotAddress(id, null)} className="button">
              <FileIcon name="restore" />
              {text(openKey(run))}
            </Link>
          </>
        )}
      </PageTitle>
      {error && <Waiting error={error} />}
      <p>
        <StateMark state={shownState(run)} />
      </p>
      {run.message !== null && <p className="notice">{plain(run.message)}</p>}
      {run.state === "running" && <Progress run={run} platform={platform} reload={reload} />}
      <dl className="facts">
        <div>
          <dt>{text("device")}</dt>
          <dd>
            <Link to={`/devices/${String(run.deviceId)}`}>{run.deviceName}</Link>
          </dd>
        </div>
        <div>
          <dt>{text("kind")}</dt>
          <dd>{kindOf(run)}</dd>
        </div>
        <div>
          <dt>{text("run.started")}</dt>
          <dd>{dateTime(run.startedAt * 1000)}</dd>
        </div>
        {run.finishedAt !== null && (
          <div>
            <dt>{text("run.took")}</dt>
            <dd>{duration(run.finishedAt - run.startedAt)}</dd>
          </div>
        )}
      </dl>
      <RunFacts run={run} />
      {run.warnings.length > 0 && (
        <section>
          <h2>{text("problems")}</h2>
          <Warnings warnings={run.warnings} shown={(path) => shownPath(path, platform)} />
          {unnamed > 0 && <p>{text("warnings.more", { count: count(unnamed) })}</p>}
        </section>
      )}
      {removing && (
        <Confirm
          title={text("backup.remove")}
          action={text("backup.remove")}
          request={() => removeSnapshot(id)}
          done={() => {
            setRemoving(false);
            void reload();
          }}
          close={() => {
            setRemoving(false);
          }}
        >
          {text("backup.remove.lost")}
        </Confirm>
      )}
    </>
  );
}
