import { useCallback, useState } from "react";

import {
  changeJob,
  fetchDevices,
  fetchRestores,
  fetchRun,
  fetchRuns,
  removeJob,
  RUNS_PER_PAGE,
  type Answer,
  type Device,
  type ErrorCode,
  type Job,
  type Platform,
  type Restore,
  type Run,
  type RunDetails,
} from "./api";
import { BackupMenu, changed, DeleteBackups, KeptMark, type Change } from "./BackupActions";
import { serverNow } from "./calendar";
import { byDay, clock, dayName, shortMoment, moment } from "./days";
import { Alarms } from "./Alarms";
import { FileIcon } from "./FileIcon";
import { bytes, count, dateTime, duration } from "./format";
import { HooksText } from "./HookFields";
import { Icon } from "./Icon";
import { JobRow, Progress } from "./JobRow";
import { fetchEverything, REFRESH_MS, type Everything } from "./Overview";
import { plain, shownPath } from "./paths";
import { Link, navigate, snapshotAddress } from "./router";
import { DamagedBackup, RunFacts, shownState, StateMark, Warnings } from "./RunParts";
import { ScheduleText } from "./Schedule";
import { text } from "./text";
import { Trial } from "./Trials";
import { Confirm, Done, ErrorText, MoreMenu, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";
import { fetchDamage, type Damage } from "./watch";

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
      <div className="lists">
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
      </div>
    </section>
  );
}

/** With the time of the answer, which says what "today" is. */
async function fetchRunsNow(
  job: number | null,
): Promise<Answer<{ runs: Run[]; damage: Damage; nowMs: number }>> {
  const [runs, damage] = await Promise.all([fetchRuns({ job, before: null }), fetchDamage()]);
  if (!runs.ok) return runs;
  if (!damage.ok) return damage;
  return { ok: true, value: { runs: runs.value, damage: damage.value, nowMs: serverNow() } };
}

/** The newest runs stay current; older ones are added on request. Of all jobs there is one group
 * for each day, as somebody looks for a backup: "the one from yesterday". A single job has hardly
 * more than one a day, so its list names the day in each line. */
function RunList({ job }: { job: number | null }) {
  const load = useCallback(() => fetchRunsNow(job), [job]);
  const { value: loaded, error, reload } = useLoaded(load, REFRESH_MS);
  const [older, setOlder] = useState<Run[]>([]);
  const [end, setEnd] = useState(false);
  const [moreError, setMoreError] = useState<ErrorCode | null>(null);
  const [chosen, setChosen] = useState<ReadonlySet<number>>(new Set());
  const [deleting, setDeleting] = useState(false);
  const [deleted, setDeleted] = useState({ amount: 0, turn: 0 });
  if (!loaded) return <Waiting error={error} />;
  const { runs: value, damage, nowMs } = loaded;
  const last = value.at(-1);
  // New runs push others off the first page; none may show up twice.
  const runs = [...value, ...older.filter((run) => !last || run.id < last.id)];
  if (runs.length === 0) return <p className="card empty">{text("runs.none")}</p>;

  const loadMore = async () => {
    const answer = await fetchRuns({ job, before: runs.at(-1)?.id ?? null });
    setMoreError(answer.ok ? null : answer.error);
    if (!answer.ok) return;
    // With everything shown so far, so nothing falls between the first page and the next.
    setOlder([...runs, ...answer.value]);
    setEnd(answer.value.length < RUNS_PER_PAGE);
  };
  const free = runs.filter(deletable);
  // Whatever was deleted or kept since is chosen no more.
  const picked = free.filter(({ id }) => chosen.has(id));
  const choose = (ids: number[], on: boolean) => {
    const next = new Set(picked.map(({ id }) => id));
    for (const id of ids) {
      if (on) next.add(id);
      else next.delete(id);
    }
    setDeleted({ amount: 0, turn: 0 });
    setChosen(next);
  };
  const take = (changes: Change[]) => {
    // Only the first page is asked for again.
    setOlder((known) => known.map((run) => changes.reduce(changed, run)));
    const gone = changes.filter((change) => "deleted" in change).length;
    setDeleted(({ amount, turn }) => ({
      // Many go in several parts while their dialog is open.
      amount: gone + (deleting ? amount : 0),
      turn: turn + 1,
    }));
    void reload();
  };
  const row = (run: Run, time: string) => (
    <RunRow
      key={run.id}
      run={run}
      time={time}
      withJob={job === null}
      damaged={damage.backups}
      chosen={picked.includes(run)}
      choose={(on) => {
        choose([run.id], on);
      }}
      changed={take}
    />
  );
  return (
    <>
      {error && <Waiting error={error} />}
      {!deleting && <Deleted key={deleted.turn} amount={deleted.amount} />}
      <div className="lists">
        {job === null ? (
          byDay(runs, (run) => run.startedAt * 1000).map(({ startMs, items }) => (
            <section key={startMs} className="day">
              <h3>{dayName(startMs, nowMs)}</h3>
              <ul className="card rows">
                {items.map((run) => row(run, clock(run.startedAt * 1000)))}
              </ul>
            </section>
          ))
        ) : (
          <ul className="card rows by-moment">
            {runs.map((run) => row(run, shortMoment(run.startedAt * 1000, nowMs)))}
          </ul>
        )}
      </div>
      <ErrorText error={moreError} />
      {!end && runs.length >= RUNS_PER_PAGE && (
        <button type="button" className="quiet" onClick={() => void loadMore()}>
          {text("more")}
        </button>
      )}
      {picked.length > 0 && (
        <div className="chosen-bar" role="region" aria-label={text("choice")}>
          <p role="status">
            <strong>{text("browse.chosen", { count: count(picked.length) })}</strong>
          </p>
          <div className="actions">
            {picked.length < free.length && (
              <button
                type="button"
                className="quiet"
                onClick={() => {
                  choose(
                    free.map(({ id }) => id),
                    true,
                  );
                }}
              >
                {text("browse.all")}
              </button>
            )}
            <button
              type="button"
              className="quiet"
              onClick={() => {
                setChosen(new Set());
              }}
            >
              {text("browse.clear")}
            </button>
            <button
              type="button"
              className="danger"
              onClick={() => {
                setDeleted({ amount: 0, turn: 0 });
                setDeleting(true);
              }}
            >
              <Icon name="remove" />
              {text("delete.submit")}
            </button>
          </div>
        </div>
      )}
      {deleting && (
        <DeleteBackups
          runs={picked}
          close={() => {
            setDeleting(false);
          }}
          changed={take}
        />
      )}
    </>
  );
}

/** How many backups just went. It has the focus, as their lines and buttons went with them. */
function Deleted({ amount }: { amount: number }) {
  if (amount === 0) return null;
  return (
    <div className="list-news">
      <Done focused>{text("delete.done", { count: count(amount) })}</Done>
    </div>
  );
}

/** A backup that is there and that nobody keeps. */
const deletable = (run: Run) => run.restorable && run.kept === undefined;

/** What kind of backup a run made; an image is always read whole, so it names itself instead. */
const kindOf = (run: Run) => text(run.image ? "image" : `kind.${run.kind}`);

/** Where a backup that restores leads: into its files, or for an image to writing it back. */
const openKey = (run: Run) => (run.image ? "image.restore" : "browse.open");

interface RunRowProps {
  run: Run;
  /** When it began, as the list around it needs it. */
  time: string;
  withJob: boolean;
  damaged: ReadonlySet<number>;
  chosen: boolean;
  choose: (on: boolean) => void;
  changed: (changes: Change[]) => void;
}

function RunRow({ run, time, withJob, damaged, chosen, choose, changed }: RunRowProps) {
  const state = shownState(run, damaged);
  return (
    <li className="row" data-chosen={chosen || undefined}>
      <span className="row-pick">
        {run.restorable && (
          <label className="pick">
            <input
              type="checkbox"
              checked={chosen}
              // A kept one is let go first, in its menu.
              disabled={!deletable(run)}
              aria-label={text("choose", { name: dateTime(run.startedAt * 1000) })}
              onChange={(event) => {
                choose(event.target.checked);
              }}
            />
          </label>
        )}
      </span>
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
        {run.kept !== undefined && run.restorable && <KeptMark label={run.kept} />}
      </span>
      <span className="row-state">
        <StateMark state={state} />
      </span>
      <span className="row-action">
        {run.restorable && (
          <>
            <Link to={snapshotAddress(run.id, null)} className="button quiet">
              <FileIcon name="restore" />
              {text(openKey(run))}
            </Link>
            <BackupMenu run={run} changed={changed} />
          </>
        )}
      </span>
    </li>
  );
}

interface HeldProps {
  job: Job;
  device: Device;
  why: NonNullable<Job["held"]>;
  reload: () => Promise<void>;
}

/** A job that is off since a move, with the way to turn it on. */
function Held({ job, device, why, reload }: HeldProps) {
  const { value: restores } = useLoaded(fetchRestores, REFRESH_MS);
  const here = restores?.filter((restore) => restore.deviceName === device.name) ?? [];
  // The job may have another name by now.
  const own = here.filter((restore) => restore.jobName === job.name);
  const { sending, error, send } = useSending();
  const turnOn = async () => {
    const answer = await send(() => changeJob(job.id, { ...job, enabled: true }));
    if (answer?.ok) await reload();
  };
  return (
    <div className={why === "restoring" ? "notice banner calm" : "notice banner"}>
      <div className="held-text">
        <p role="status">{text(`held.${why}`)}</p>
        {here.length > 0 && (
          <>
            <p>{text("held.restores")}</p>
            <ul>
              {(own.length > 0 ? own : here).map((restore) => (
                <li key={restore.id}>
                  <Link to={`/restores/${String(restore.id)}`}>
                    {text("restore.source", {
                      job: restore.jobName,
                      when: dateTime(restore.snapshotAt * 1000),
                    })}
                  </Link>
                </li>
              ))}
            </ul>
          </>
        )}
      </div>
      {/* While the files come it turns on by itself, and too early it would back up gaps. */}
      {why === "restore_failed" && (
        <button type="button" className="quiet" disabled={sending} onClick={() => void turnOn()}>
          {text("held.on")}
        </button>
      )}
      <div role="alert">
        <ErrorText error={error} />
      </div>
    </div>
  );
}

/** The damaged backups of a job of the last weeks, each with its time. */
function damagedOf(job: Job, { overview, damage }: Everything): ReadonlyMap<number, number> {
  const known = [...overview.latest, ...overview.history].filter(
    ({ id, jobId }) => jobId === job.id && damage.backups.has(id),
  );
  return new Map(known.map((run) => [run.id, run.startedAt]));
}

interface DamagedBackupsProps {
  damaged: ReadonlyMap<number, number>;
  nowMs: number;
}

/** Names the damaged backups of a job, with what to do. */
function DamagedBackups({ damaged, nowMs }: DamagedBackupsProps) {
  if (damaged.size === 0) return null;
  return (
    <div className="notice damaged">
      <p>
        <strong>{text("damaged.job")}</strong>
      </p>
      <ul>
        {[...damaged].slice(0, DAMAGED_SHOWN).map(([id, startedAt]) => (
          <li key={id}>
            <Link to={`/runs/${String(id)}`}>{moment(startedAt * 1000, nowMs)}</Link>
          </li>
        ))}
      </ul>
      {damaged.size > DAMAGED_SHOWN && (
        <p>{text("warnings.more", { count: count(damaged.size - DAMAGED_SHOWN) })}</p>
      )}
      <p>{text("damaged.next")}</p>
    </div>
  );
}

const DAMAGED_SHOWN = 5;

export function JobPage({ id }: { id: number }) {
  const { value, error, reload } = useLoaded(fetchEverything, REFRESH_MS);
  const [removing, setRemoving] = useState(false);
  if (!value) return <Waiting error={error} />;
  const job = value.jobs.find((known) => known.id === id);
  const device = value.devices.find((known) => known.id === job?.deviceId);
  if (!job || !device) return <Waiting error="not_found" />;
  const damaged = damagedOf(job, value);
  return (
    <>
      <PageTitle title={job.name}>
        <Link to={`/jobs/${String(id)}/edit`} className="button quiet">
          {text("edit")}
        </Link>
        <MoreMenu label={text("run.more", { job: job.name })}>
          <button
            type="button"
            className="plain danger-text"
            onClick={() => {
              setRemoving(true);
            }}
          >
            {text("job.remove.short")}
          </button>
        </MoreMenu>
      </PageTitle>
      <p className="subtitle">
        <Icon name="computer" />
        <Link to={`/devices/${String(device.id)}`}>{device.name}</Link>
      </p>
      {error && <Waiting error={error} />}
      <Alarms all={value} reload={reload} jobs={[job]} />
      {job.held && <Held job={job} device={device} why={job.held} reload={reload} />}
      <DamagedBackups damaged={damaged} nowMs={value.nowMs} />
      <div className="card job-facts">
        <ul className="jobs">
          <JobRow job={job} device={device} all={value} reload={reload} alone />
        </ul>
        <h2>{text("job.paths")}</h2>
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
        <h2>{text("schedule")}</h2>
        <ScheduleText job={job} />
        {job.hooks && <HooksText hooks={job.hooks} />}
        <p className="muted">{text(job.image ? "image.hint" : "kind.hint")}</p>
      </div>
      {!job.image && (
        <Trial
          job={job}
          device={device}
          hasBackup={value.overview.latest.some((run) => run.jobId === id)}
          damage={damaged.size > 0 ? value.damage : null}
        />
      )}
      <h2 className="runs-title">{text("backups")}</h2>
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
  damage: Damage;
  platform: Platform;
}

async function fetchRunAndPlatform(id: number): Promise<Answer<RunAndPlatform>> {
  const [run, devices, damage] = await Promise.all([fetchRun(id), fetchDevices(), fetchDamage()]);
  if (!run.ok) return run;
  if (!devices.ok) return devices;
  if (!damage.ok) return damage;
  const device = devices.value.find((known) => known.id === run.value.deviceId);
  return device
    ? { ok: true, value: { run: run.value, damage: damage.value, platform: device.platform } }
    : { ok: false, error: "not_found" };
}

export function RunPage({ id }: { id: number }) {
  const load = useCallback(() => fetchRunAndPlatform(id), [id]);
  const { value, error, reload } = useLoaded(load, REFRESH_MS);
  const [deleted, setDeleted] = useState(false);
  if (!value) return <Waiting error={error} />;
  const { run, damage, platform } = value;
  const state = shownState(run, damage.backups);
  const unnamed = run.stats.filesSkipped - run.warnings.length;
  return (
    <>
      <PageTitle title={text("run.title", { job: run.jobName })}>
        {run.restorable && (
          <>
            <Link to={snapshotAddress(id, null)} className="button">
              <FileIcon name="restore" />
              {text(openKey(run))}
            </Link>
            <BackupMenu
              run={run}
              changed={(changes) => {
                setDeleted(changes.some((change) => "deleted" in change));
                void reload();
              }}
            />
          </>
        )}
      </PageTitle>
      {deleted && <Deleted amount={1} />}
      {error && <Waiting error={error} />}
      <p className="subtitle">
        <StateMark state={state} />
        {run.kept !== undefined && run.restorable && <KeptMark label={run.kept} />}
      </p>
      {state === "damaged" && <DamagedBackup />}
      {run.message !== null && <p className="notice">{plain(run.message)}</p>}
      {run.state === "running" && <Progress run={run} platform={platform} reload={reload} />}
      <section className="card run-facts">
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
      </section>
      {run.warnings.length > 0 && (
        <section className="card">
          <h2>{text("problems")}</h2>
          <Warnings warnings={run.warnings} shown={(path) => shownPath(path, platform)} />
          {unnamed > 0 && <p>{text("warnings.more", { count: count(unnamed) })}</p>}
        </section>
      )}
    </>
  );
}
