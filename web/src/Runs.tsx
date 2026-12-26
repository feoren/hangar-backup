import { useCallback, useEffect, useRef, useState } from "react";

import {
  changeLatest,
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
  type Restore,
  type Run,
  type RunDetails,
} from "./api";
import {
  BackupMenu,
  changed,
  DeleteBackups,
  isLocked,
  KeptMark,
  lockedUntil,
  LockedMark,
  type Change,
} from "./BackupActions";
import { serverNow } from "./calendar";
import { byDay, clock, dayName, shortMoment, moment } from "./days";
import { Alarms } from "./Alarms";
import { Concerns } from "./Concerns";
import { FileIcon } from "./FileIcon";
import { bytes, count, dateTime, duration } from "./format";
import { Gaps } from "./Gaps";
import { ALL_RUNS, HistoryFilter, isFiltered } from "./HistoryFilter";
import { HooksText } from "./HookFields";
import { Icon } from "./Icon";
import { isPaused, JobRow, Progress } from "./JobRow";
import { tabOf } from "./live";
import { REFRESH_MS, useEverything, type Everything } from "./Overview";
import { plain, shownPath } from "./paths";
import { Paused } from "./Pause";
import { Why } from "./reason";
import { useRights } from "./rights";
import {
  historyAddress,
  largeAddress,
  Link,
  navigate,
  snapshotAddress,
  type RunFilter,
} from "./router";
import { DamagedBackup, RunFacts, shownState, StateMark, TargetDisk } from "./RunParts";
import { ScheduleText } from "./Schedule";
import { text } from "./text";
import { TransferItem } from "./TransferPage";
import { Trial } from "./Trials";
import { belowDevice, belowJobOf } from "./trail";
import { Confirm, Done, ErrorText, MoreMenu, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

export function History({ filter = ALL_RUNS }: { filter?: RunFilter }) {
  const { device, job, result } = filter;
  return (
    <>
      <PageTitle title={text("nav.runs")} />
      <HistoryFilter filter={filter} />
      {/* A choice of a job or a result is about backups. */}
      {job === null && result === null && <Restores device={device} />}
      <h2 className="runs-title">{text("backups")}</h2>
      {/* Another choice begins at the newest again, with nothing chosen. */}
      <RunList key={historyAddress(filter)} device={device} job={job} result={result} withJobs />
    </>
  );
}

async function fetchRestoresNow(): Promise<Answer<{ restores: Restore[]; nowMs: number }>> {
  const restores = await fetchRestores();
  return restores.ok
    ? { ok: true, value: { restores: restores.value, nowMs: serverNow() } }
    : restores;
}

/** The way back to a restore for whoever has left its page, of all computers or just one. */
function Restores({ device }: { device: number | null }) {
  const { value: loaded } = useLoaded(fetchRestoresNow, REFRESH_MS);
  if (!loaded) return null;
  const { restores, nowMs } = loaded;
  const value = restores.filter(({ deviceId }) => device === null || deviceId === device);
  if (value.length === 0) return null;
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
                <small>
                  {text("restore.on", { device: restore.deviceName })}
                  {restore.rescue && `, ${text("restore.by_stick")}`}
                </small>
                {restore.rescueDisk && <TargetDisk disk={restore.rescueDisk} />}
              </span>
              <span className="row-state">
                {restore.state === "running" ? (
                  <StateMark
                    state="running"
                    label={text(restore.rescue ? "state.running" : "restore.open")}
                  />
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
async function fetchRunsNow(filter: RunFilter): Promise<Answer<{ runs: Run[]; nowMs: number }>> {
  const runs = await fetchRuns({ ...filter, before: null });
  return runs.ok ? { ok: true, value: { runs: runs.value, nowMs: serverNow() } } : runs;
}

/** How many backups stand there at first: the newest are what somebody comes for. */
const FIRST_OF_ALL = 20;
const FIRST_OF_JOB = 10;

interface RunListProps extends RunFilter {
  /** Not on the page of a job: grouped by day, and each line says of which job it is. */
  withJobs?: boolean;
}

/** The newest runs stay current; older ones are added on request. Of all jobs there is one group
 * for each day, as somebody looks for a backup: "the one from yesterday". A single job has hardly
 * more than one a day, so its list names the day in each line. */
function RunList({ device, job, result, withJobs }: RunListProps) {
  const { manage } = useRights();
  const load = useCallback(() => fetchRunsNow({ device, job, result }), [device, job, result]);
  const { value: loaded, error, reload } = useLoaded(load, REFRESH_MS);
  const [older, setOlder] = useState<Run[]>([]);
  const [end, setEnd] = useState(false);
  const [moreError, setMoreError] = useState<ErrorCode | null>(null);
  const [chosen, setChosen] = useState<ReadonlySet<number>>(new Set());
  const [deleting, setDeleting] = useState(false);
  const [deleted, setDeleted] = useState({ amount: 0, turn: 0 });
  // The oldest one that is on the screen by request, so nobody loses sight of what they chose.
  const [downTo, setDownTo] = useState(Infinity);
  // The one the focus goes to; an object, as the same one may be asked for twice.
  const [next, setNext] = useState<{ id: number } | null>(null);
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!next) return;
    list.current?.querySelector<HTMLElement>(`[data-run="${String(next.id)}"] a`)?.focus();
  }, [next]);
  if (!loaded) return <Waiting error={error} />;
  const { runs: value, nowMs } = loaded;
  const last = value.at(-1);
  // New runs push others off the first page; none may show up twice.
  const known = [...value, ...older.filter((run) => !last || run.id < last.id)];
  // Whoever wants more than the last few says so; one more line is shown rather than a button for it.
  const first = withJobs ? FIRST_OF_ALL : FIRST_OF_JOB;
  const shown = Math.max(first, known.filter(({ id }) => id >= downTo).length);
  const few = known.length > shown + 1;
  const runs = few ? known.slice(0, shown) : known;
  if (runs.length === 0) {
    const narrowed = withJobs && isFiltered({ device, job, result });
    return (
      <p className="card empty" role="status">
        {text(narrowed ? "filter.none" : "runs.none")}
      </p>
    );
  }

  const loadMore = async () => {
    // The button may be gone after this: the focus goes on to the first line that is new.
    if (few) {
      setDownTo(0);
      setNext(known[shown] ?? null);
      return;
    }
    const answer = await fetchRuns({ device, job, result, before: runs.at(-1)?.id ?? null });
    setMoreError(answer.ok ? null : answer.error);
    if (!answer.ok) return;
    // With everything shown so far, so nothing falls between the first page and the next.
    setOlder([...runs, ...answer.value]);
    setEnd(answer.value.length < RUNS_PER_PAGE);
    setDownTo(0);
    setNext(answer.value[0] ?? runs.at(-1) ?? null);
  };
  const free = runs.filter((run) => deletable(run, nowMs));
  // Whatever was deleted or kept since is chosen no more.
  const picked = free.filter(({ id }) => chosen.has(id));
  const choose = (ids: number[], on: boolean) => {
    const now = new Set(picked.map(({ id }) => id));
    for (const id of ids) {
      if (on) now.add(id);
      else now.delete(id);
    }
    setDeleted({ amount: 0, turn: 0 });
    setChosen(now);
    setDownTo((before) => Math.min(before, runs.at(-1)?.id ?? before));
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
      nowMs={nowMs}
      withJob={withJobs === true}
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
      <div ref={list} className="lists" data-still={!manage || undefined}>
        {withJobs ? (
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
      {(few || (!end && runs.length >= RUNS_PER_PAGE)) && (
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

/** A backup that is there, that nobody keeps and whose lock period is over. */
const deletable = (run: Run, nowMs: number) =>
  run.restorable && run.kept === undefined && !isLocked(run, nowMs);

/** What kind of backup a run made; an image is always read whole, so it names itself instead. */
const kindOf = (run: Run) => text(run.image ? "image" : `kind.${run.kind}`);

/** Where a backup that restores leads: into its files, or for an image to the ways back. */
const openKey = (run: Run) => (run.image ? "restore" : "browse.open");

interface RunRowProps {
  run: Run;
  /** When it began, as the list around it needs it. */
  time: string;
  nowMs: number;
  withJob: boolean;
  chosen: boolean;
  choose: (on: boolean) => void;
  changed: (changes: Change[]) => void;
}

function RunRow({ run, time, nowMs, withJob, chosen, choose, changed }: RunRowProps) {
  const { manage } = useRights();
  const locked = isLocked(run, nowMs);
  return (
    <li className="row" data-run={run.id} data-chosen={chosen || undefined}>
      <span className="row-pick">
        {manage && run.restorable && (
          <label className="pick">
            <input
              type="checkbox"
              checked={chosen}
              // A kept one is let go first, in its menu; the mark beside it says until when a
              // locked one stays.
              disabled={!deletable(run, nowMs)}
              title={locked ? text("lock.why", { when: lockedUntil(run) }) : undefined}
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
        <LockedMark run={run} nowMs={nowMs} />
      </span>
      <span className="row-state">
        <StateMark state={shownState(run)} />
        {run.trigger === "connected" && <small>{text("trigger.connected")}</small>}
      </span>
      <span className="row-action">
        {run.restorable && (
          <>
            {(manage || !run.image) && (
              <Link to={snapshotAddress(run.id, null)} className="button quiet">
                <FileIcon name="restore" />
                {text(openKey(run))}
              </Link>
            )}
            <BackupMenu run={run} nowMs={nowMs} changed={changed} />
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
  const { manage } = useRights();
  const { value: restores } = useLoaded(fetchRestores, REFRESH_MS);
  const here = restores?.filter((restore) => restore.deviceId === device.id) ?? [];
  // The job may have another name by now.
  const own = here.filter((restore) => restore.jobName === job.name);
  const { sending, error, send } = useSending();
  const turnOn = async () => {
    const answer = await send(() => changeLatest(job.id, (now) => ({ ...now, enabled: true })));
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
      {manage && why === "restore_failed" && (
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

/** Stops the backups a job makes by itself, and lets them go on. */
function Pausing({ job, reload }: { job: Job; reload: () => Promise<void> }) {
  const { manage } = useRights();
  const { sending, error, send } = useSending();
  const paused = isPaused(job);
  if (!manage) return paused && <p className="muted">{text("job.paused")}</p>;
  // Since a move something else decides when it begins; by hand there is nothing to pause.
  if (job.held || (!paused && job.schedules.length === 0 && !job.onConnect)) return null;
  const turn = async () => {
    if (sending) return;
    // Since a move began, something else decides when the job is on.
    const change = (now: Job) => (now.held ? null : { ...now, enabled: paused });
    const answer = await send(() => changeLatest(job.id, change));
    if (answer?.ok) await reload();
  };
  return (
    <div className="pausing">
      <div role="status">{paused && <p className="notice">{text("job.paused.text")}</p>}</div>
      <button type="button" className="quiet" aria-disabled={sending} onClick={() => void turn()}>
        {text(paused ? "job.resume" : "job.pause")}
      </button>
      <div role="alert">
        <ErrorText error={error} />
      </div>
    </div>
  );
}

/** The damaged backups of a job of the last weeks, each with its time. */
function damagedOf(job: Job, { overview }: Everything): ReadonlyMap<number, number> {
  const known = [...overview.latest, ...overview.history].filter(
    ({ jobId, damaged }) => jobId === job.id && damaged,
  );
  return new Map(known.map((run) => [run.id, run.startedAt]));
}

interface DamagedBackupsProps {
  damaged: ReadonlyMap<number, number>;
  nowMs: number;
}

/** Names the damaged backups of a job, with what to do. */
function DamagedBackups({ damaged, nowMs }: DamagedBackupsProps) {
  const { manage } = useRights();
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
      <p>{text(manage ? "damaged.next" : "damaged.tell")}</p>
    </div>
  );
}

const DAMAGED_SHOWN = 5;

export function JobPage({ id }: { id: number }) {
  const { manage } = useRights();
  const { value, error, reload } = useEverything();
  const [removing, setRemoving] = useState(false);
  if (!value) return <Waiting error={error} />;
  const job = value.jobs.find((known) => known.id === id);
  const device = value.devices.find((known) => known.id === job?.deviceId);
  if (!job || !device) return <Waiting error="not_found" />;
  const damaged = damagedOf(job, value);
  return (
    <>
      <PageTitle title={job.name} trail={belowDevice(device)}>
        {manage && (
          <>
            <Link to={`/jobs/${String(id)}/edit`} className="button quiet">
              {text("edit")}
            </Link>
            <MoreMenu label={text("run.more", { job: job.name })}>
              <TransferItem job={job} devices={value.devices} />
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
          </>
        )}
      </PageTitle>
      {error && <Waiting error={error} />}
      {device.detached ? (
        <p className="notice still">{text(manage ? "detached.text" : "detached.tell")}</p>
      ) : (
        <Paused device={device} nowMs={value.nowMs} reload={reload} />
      )}
      <Alarms all={value} reload={reload} jobs={[job]} />
      <Concerns all={value} reload={reload} jobs={[job]} />
      {job.held && <Held job={job} device={device} why={job.held} reload={reload} />}
      <DamagedBackups damaged={damaged} nowMs={value.nowMs} />
      <div className="card job-facts">
        <ul className="jobs">
          <JobRow job={job} device={device} all={value} reload={reload} alone />
        </ul>
        <div className="job-parts">
          <section aria-labelledby="job-what">
            <h2 id="job-what">{text("job.paths")}</h2>
            {job.image?.disk ? (
              <p>
                {text("disk.of", { size: bytes(job.image.disk.bytes) })}
                <br />
                <small className="muted">
                  {text("disk.serial", { serial: plain(job.image.disk.serial.trim()) })},{" "}
                  {text("disk.seen", { path: plain(job.image.source) })}
                </small>
              </p>
            ) : job.image ? (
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
            {manage && !job.image && value.overview.latest.some((run) => run.jobId === id) && (
              <p>
                <Link to={largeAddress(id, null)}>{text("large")}</Link>
              </p>
            )}
          </section>
          <section aria-labelledby="job-when">
            <h2 id="job-when">{text("schedule")}</h2>
            <ScheduleText job={job} />
            {!device.detached && <Pausing job={job} reload={reload} />}
          </section>
        </div>
        {job.hooks && <HooksText hooks={job.hooks} />}
        <p className="muted">
          {text(job.image?.disk ? "disk.note.slow" : job.image ? "image.hint" : "kind.hint")}
        </p>
      </div>
      {manage && !job.image && (
        <Trial
          job={job}
          device={device}
          hasBackup={value.overview.latest.some((run) => run.jobId === id)}
          damage={damaged.size > 0 ? value.damage : null}
        />
      )}
      <h2 className="runs-title">{text("backups")}</h2>
      <RunList device={null} job={id} result={null} />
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

interface RunAndDevice {
  run: RunDetails;
  device: Device;
  nowMs: number;
}

async function fetchRunAndDevice(id: number): Promise<Answer<RunAndDevice>> {
  const [run, devices] = await Promise.all([fetchRun(id), fetchDevices()]);
  if (!run.ok) return run;
  if (!devices.ok) return devices;
  const device = devices.value.find((known) => known.id === run.value.deviceId);
  return device
    ? { ok: true, value: { run: run.value, device, nowMs: serverNow() } }
    : { ok: false, error: "not_found" };
}

const isRunning = ({ run }: { run: Run }) => run.state === "running";

export function RunPage({ id }: { id: number }) {
  const load = useCallback(() => fetchRunAndDevice(id), [id]);
  const { value, error, reload } = useLoaded(load, REFRESH_MS, isRunning);
  const { manage } = useRights();
  const [deleted, setDeleted] = useState(false);
  if (!value) return <Waiting error={error} />;
  const { run, device, nowMs } = value;
  const { platform } = device;
  const state = shownState(run);
  const unnamed = run.stats.filesSkipped - run.warnings.length;
  return (
    <>
      <PageTitle
        title={text("run.title", { job: run.jobName })}
        trail={belowJobOf(run)}
        tab={run.state === "running" ? tabOf([run]) : null}
      >
        {run.restorable && (
          <>
            {(manage || !run.image) && (
              <Link to={snapshotAddress(id, null)} className="button">
                <FileIcon name="restore" />
                {text(openKey(run))}
              </Link>
            )}
            <BackupMenu
              run={run}
              nowMs={nowMs}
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
        <LockedMark run={run} nowMs={nowMs} />
      </p>
      {state === "damaged" && <DamagedBackup />}
      {run.message !== null && (
        <p className={state === "postponed" ? "notice still" : "notice"}>
          <Why reason={run.reason} message={run.message} />
        </p>
      )}
      {run.state === "running" && (
        <>
          <Paused device={device} nowMs={nowMs} reload={reload} />
          <Progress
            run={run}
            platform={platform}
            pause={device.pause}
            nowMs={nowMs}
            reload={reload}
          />
        </>
      )}
      <Gaps run={run} device={device}>
        {unnamed > 0 && <p>{text("warnings.more", { count: count(unnamed) })}</p>}
      </Gaps>
      <section className="card run-facts">
        <dl className="facts">
          <div>
            <dt>{text("kind")}</dt>
            <dd>{kindOf(run)}</dd>
          </div>
          <div>
            <dt>{text("trigger")}</dt>
            <dd>{text(`trigger.${run.trigger}`)}</dd>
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
    </>
  );
}
