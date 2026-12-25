import { useEffect, useRef, useState } from "react";

import {
  cancelCommand,
  cancelRun,
  fetchCommand,
  isLostOnTheWay,
  runJob,
  type Device,
  type Job,
  type Kind,
  type Pause,
  type Platform,
  type Run,
  type WaitingRun,
} from "./api";
import { ago, bytes, count } from "./format";
import { Icon } from "./Icon";
import { LiveProgress } from "./LiveProgress";
import type { Everything } from "./Overview";
import { plain, shownPath } from "./paths";
import { AskToResume, Waits } from "./Pause";
import { useRights } from "./rights";
import { Link, snapshotAddress } from "./router";
import { DayStrip, shownState, StateMark } from "./RunParts";
import { text } from "./text";
import { ErrorText, MoreMenu, useSending } from "./ui";

interface JobRowProps {
  job: Job;
  device: Device;
  all: Everything;
  reload: () => Promise<void>;
  /** On the job's own page: it names the job itself. */
  alone?: boolean;
}

/** One job with its last days, what it is doing and the button to start it. */
export function JobRow({ job, device, all, reload, alone }: JobRowProps) {
  const { manage } = useRights();
  const { overview, nowMs } = all;
  const running = overview.running.find((run) => run.jobId === job.id);
  const waiting = overview.waiting.find((order) => order.jobId === job.id);
  const busy = overview.running.some((run) => run.deviceId === device.id);
  const latest = overview.latest.find((run) => run.jobId === job.id);
  const history = overview.history.filter((run) => run.jobId === job.id);
  const newest = newestRestorable([...(latest ? [latest] : []), ...history]);
  const source = job.image
    ? job.image.disk
      ? text("disk.of", { size: bytes(job.image.disk.bytes) })
      : text("image.of", { source: plain(job.image.source) })
    : job.paths.map((path) => shownPath(path, device.platform)).join(", ");
  return (
    <li className={alone ? "job alone" : "job"}>
      {!alone && (
        <div className="job-name">
          <Link to={`/jobs/${String(job.id)}`}>{job.name}</Link>
          {/* Often cut off on its one line. */}
          <small title={source}>{source}</small>
        </div>
      )}
      <div className="job-last">
        {latest ? (
          <>
            <StateMark state={shownState(latest)} />
            <small>{ago(latest.finishedAt ?? latest.startedAt, nowMs)}</small>
          </>
        ) : (
          !running && <small>{text("job.never")}</small>
        )}
        {/* Its own page says it at length. */}
        {!alone && !device.detached && isPaused(job) && <small>{text("job.paused")}</small>}
      </div>
      <DayStrip history={history} nowMs={nowMs} />
      <div className="job-actions">
        {/* Who looks for yesterday's file looks here first. An image has several ways back. */}
        {newest !== null && (manage || !job.image) && (
          <Link to={snapshotAddress(newest, null)} className="button quiet files">
            <Icon name="restore" />
            {text(job.image ? "restore" : "job.files")}
          </Link>
        )}
        {!running && manage && !device.detached && (
          <StartButton
            job={job}
            device={device}
            waiting={waiting ?? null}
            busy={busy}
            hasBackup={latest !== undefined}
            reload={reload}
          />
        )}
      </div>
      {/* Below, with the room of the whole row: how far it is wants to be read. */}
      {running && (
        <div className="job-running">
          <Progress
            run={running}
            platform={device.platform}
            pause={device.pause}
            nowMs={nowMs}
            reload={reload}
          />
        </div>
      )}
    </li>
  );
}

/** Whether somebody paused it; one that waits since a move is off for another reason. */
export const isPaused = ({ enabled, held }: Pick<Job, "enabled" | "held">) =>
  !enabled && held === undefined;

/** The newest backup files can be taken back from, or `null` when there is none. */
export function newestRestorable(runs: { id: number; startedAt: number; restorable: boolean }[]) {
  const usable = runs.filter(({ restorable }) => restorable);
  if (usable.length === 0) return null;
  return usable.reduce((newest, run) => (run.startedAt > newest.startedAt ? run : newest)).id;
}

interface ProgressProps {
  run: Run;
  platform: Platform;
  /** The one of its device, for a run that is held. */
  pause: Pause | null;
  nowMs: number;
  reload: () => Promise<void>;
}

/** What a run did so far: files, or for an image how much of its source it has read. */
function progressText({ image, stats, expected }: Run) {
  if (expected && !image) {
    return text("live.of", {
      done: count(stats.files),
      total: count(Math.max(stats.files, expected.files)),
      size: bytes(stats.bytes),
      all: bytes(Math.max(stats.bytes, expected.bytes)),
    });
  }
  return image
    ? text("progress.image", { read: bytes(stats.bytesRead), size: bytes(stats.bytes) })
    : text("progress", { files: count(stats.files), size: bytes(stats.bytes) });
}

export function Progress({ run, platform, pause, nowMs, reload }: ProgressProps) {
  const { manage } = useRights();
  const { error, send } = useSending();
  const [cancelled, setCancelled] = useState(false);
  const cancel = async () => {
    const answer = await send(() => cancelRun(run.id));
    if (answer?.ok) setCancelled(true);
    await reload();
  };
  return (
    <div className="progress">
      {/* Nothing moves while it waits. */}
      {run.held ? <Waits pause={pause} nowMs={nowMs} /> : <LiveProgress run={run} nowMs={nowMs} />}
      <small>{progressText(run)}</small>
      <small className="path">
        {run.currentPath === null ? "" : shownPath(run.currentPath, platform)}
      </small>
      {manage && (
        <button type="button" className="quiet" disabled={cancelled} onClick={() => void cancel()}>
          {text(cancelled ? "run.cancelling" : "cancel")}
        </button>
      )}
      <ErrorText error={error} />
    </div>
  );
}

interface StartButtonProps {
  job: Job;
  device: Device;
  /** An order the device has not begun, also one given elsewhere. */
  waiting: WaitingRun | null;
  /** Whether another backup runs on the device. */
  busy: boolean;
  hasBackup: boolean;
  reload: () => Promise<void>;
  /** Where it is not the usual button beside a job: what it says there, and it stands alone. */
  label?: string;
  /** It is what the page is there for. */
  main?: boolean;
}

const ASK_AGAIN_MS = 1500;

/** Orders a backup and says what it waits for until it begins. */
export function StartButton(props: StartButtonProps) {
  const { job, device, waiting, busy, hasBackup, reload, label, main = false } = props;
  const { sending, error, send } = useSending();
  const [order, setOrder] = useState<number | null>(null);
  const [refused, setRefused] = useState(false);
  /** What was asked for while the computer is paused. */
  const [asked, setAsked] = useState<Kind | null>(null);
  // The order somebody took back here: no refusal of the device.
  const withdrawn = useRef<number | null>(null);
  const open = order ?? waiting?.commandId ?? null;

  useEffect(() => {
    if (order === null) return;
    let timer: ReturnType<typeof setTimeout>;
    let current = true;
    const ask = async () => {
      const status = await fetchCommand(order);
      if (!current) return;
      const waits = status.ok ? status.value.result === null : isLostOnTheWay(status.error);
      if (waits) {
        timer = setTimeout(() => void ask(), ASK_AGAIN_MS);
        return;
      }
      const failed = status.ok && status.value.result?.result === "failed";
      setRefused(failed && withdrawn.current !== order);
      await reload();
      setOrder(null);
    };
    timer = setTimeout(() => void ask(), ASK_AGAIN_MS);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [order, reload]);

  const start = async (kind: Kind) => {
    setRefused(false);
    const answer = await send(() => runJob(job.id, kind));
    if (answer?.ok) setOrder(answer.value.id);
    // Paused since this page was read.
    else if (answer?.error === "paused") setAsked(kind);
  };
  const ask = async (kind: Kind) => {
    if (device.pause) setAsked(kind);
    else await start(kind);
  };
  const withdraw = async (id: number) => {
    withdrawn.current = id;
    await send(() => cancelCommand(id));
    await reload();
    setOrder(null);
  };
  const reason = !device.online
    ? "run.waits"
    : device.pause
      ? "pause.waits.open"
      : busy || waiting?.taken
        ? "run.queued"
        : "run.ordered";

  return (
    <div className="start-run">
      {open === null && job.held === "restoring" ? (
        // A backup now would miss what is still on its way.
        <small>{text("moved.off")}</small>
      ) : open === null ? (
        <>
          {/* Calm beside every job; the page keeps one main button. The job's own kind, or a full
              one before there is any backup to build on. An image is always read whole. */}
          <button
            type="button"
            className={main ? undefined : "quiet"}
            disabled={sending}
            onClick={() => void ask(hasBackup && !job.image ? job.method : "full")}
          >
            {label ?? text("run.start")}
          </button>
          {hasBackup && !job.image && label === undefined && (
            <MoreMenu label={text("run.more", { job: job.name })}>
              <button
                type="button"
                className="plain"
                disabled={sending}
                onClick={() => void ask("full")}
              >
                {text("run.full")}
                <small>{text("run.full.hint")}</small>
              </button>
            </MoreMenu>
          )}
        </>
      ) : (
        <>
          <small role="status">{text(reason)}</small>
          <button
            type="button"
            className="quiet"
            disabled={sending}
            onClick={() => void withdraw(open)}
          >
            {text("cancel")}
          </button>
        </>
      )}
      {refused && <p className="error">{text("run.refused")}</p>}
      <ErrorText error={asked === null ? error : null} />
      {asked !== null && (
        <AskToResume
          device={device}
          start={async () => {
            await start(asked);
            // The computer goes on, also where the backup was refused.
            await reload();
          }}
          close={() => {
            setAsked(null);
          }}
        />
      )}
    </div>
  );
}
