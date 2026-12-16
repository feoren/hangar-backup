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
  type Run,
  type RunDetails,
} from "./api";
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
      <RunTable job={null} />
    </>
  );
}

/** The way back to a restore for whoever has left its page. */
function Restores() {
  const { value } = useLoaded(fetchRestores, REFRESH_MS);
  if (!value || value.length === 0) return null;
  return (
    <section>
      <h2>{text("restores")}</h2>
      <div className="scroll card">
        <table>
          <thead>
            <tr>
              <th scope="col">{text("run.started")}</th>
              <th scope="col">{text("restore.from")}</th>
              <th scope="col">{text("restore.device")}</th>
              <th scope="col">{text("run.result")}</th>
            </tr>
          </thead>
          <tbody>
            {value.map((restore) => (
              <tr key={restore.id}>
                <td>
                  <Link to={`/restores/${String(restore.id)}`}>
                    {dateTime(restore.orderedAt * 1000)}
                  </Link>
                </td>
                <td>
                  {restore.jobName}
                  <small>{dateTime(restore.snapshotAt * 1000)}</small>
                </td>
                <td>{restore.deviceName}</td>
                <td>
                  {restore.state === "running" ? (
                    text("restore.open")
                  ) : (
                    <StateMark state={restore.state} />
                  )}
                  {restore.kept > 0 && (
                    <small>
                      {text("restore.kept")}: {count(restore.kept)}
                    </small>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </section>
  );
}

/** The newest runs stay current; older ones are added on request. */
function RunTable({ job }: { job: number | null }) {
  const load = useCallback(() => fetchRuns({ job, before: null }), [job]);
  const { value, error } = useLoaded(load, REFRESH_MS);
  const [older, setOlder] = useState<Run[]>([]);
  const [end, setEnd] = useState(false);
  const [moreError, setMoreError] = useState<ErrorCode | null>(null);
  if (!value) return <Waiting error={error} />;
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
      <div className="scroll card">
        <table>
          <thead>
            <tr>
              <th scope="col">{text("run.started")}</th>
              {job === null && <th scope="col">{text("job")}</th>}
              <th scope="col">{text("kind")}</th>
              <th scope="col">{text("run.result")}</th>
              <th scope="col" className="number extra">
                {text("stats.size")}
              </th>
              <th scope="col" className="number extra">
                {text("stats.uploaded")}
              </th>
              <th scope="col" className="extra">
                <span className="unseen">{text("backup.open")}</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {runs.map((run) => (
              <tr key={run.id}>
                <td>
                  <Link to={`/runs/${String(run.id)}`}>{dateTime(run.startedAt * 1000)}</Link>
                </td>
                {job === null && (
                  <td>
                    {run.jobName}
                    <small>{run.deviceName}</small>
                  </td>
                )}
                <td>{text(`kind.${run.kind}`)}</td>
                <td>
                  <StateMark state={shownState(run)} />
                </td>
                <td className="number extra">{bytes(run.stats.bytes)}</td>
                <td className="number extra">{bytes(run.stats.bytesUploaded)}</td>
                <td className="extra">
                  {run.restorable && (
                    <Link to={snapshotAddress(run.id, null)}>{text("backup.open")}</Link>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      <ErrorText error={moreError} />
      {!end && runs.length >= RUNS_PER_PAGE && (
        <button type="button" className="quiet" onClick={() => void loadMore()}>
          {text("more")}
        </button>
      )}
    </>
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
        <ul>
          {job.paths.map((path) => (
            <li key={path}>
              <code>{shownPath(path, device.platform)}</code>
            </li>
          ))}
        </ul>
        <ul className="jobs">
          <JobRow job={job} device={device} all={value} reload={reload} alone />
        </ul>
        <h2>{text("schedule")}</h2>
        <ScheduleText job={job} />
        <p className="muted">{text("kind.hint")}</p>
      </div>
      <h2>{text("nav.runs")}</h2>
      <RunTable job={id} />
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
              {text("backup.open")}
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
          <dd>{text(`kind.${run.kind}`)}</dd>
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
