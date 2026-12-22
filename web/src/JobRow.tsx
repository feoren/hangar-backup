import { useEffect, useRef, useState, type ReactNode } from "react";

import {
  cancelCommand,
  cancelRun,
  fetchCommand,
  runJob,
  type Device,
  type Job,
  type Kind,
  type Platform,
  type Run,
  type WaitingRun,
} from "./api";
import { ago, bytes, count } from "./format";
import { Icon } from "./Icon";
import type { Everything } from "./Overview";
import { plain, shownPath } from "./paths";
import { Link, snapshotAddress } from "./router";
import { DayStrip, shownState, StateMark } from "./RunParts";
import { text } from "./text";
import { ErrorText, useSending } from "./ui";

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
  const { overview, nowMs } = all;
  const running = overview.running.find((run) => run.jobId === job.id);
  const waiting = overview.waiting.find((order) => order.jobId === job.id);
  const busy = overview.running.some((run) => run.deviceId === device.id);
  const latest = overview.latest.find((run) => run.jobId === job.id);
  const history = overview.history.filter((run) => run.jobId === job.id);
  const newest = newestRestorable([...(latest ? [latest] : []), ...history]);
  return (
    <li className={alone ? "job alone" : "job"}>
      {!alone && (
        <div className="job-name">
          <Link to={`/jobs/${String(job.id)}`}>{job.name}</Link>
          <small>
            {job.image
              ? text("image.of", { source: plain(job.image.source) })
              : job.paths.map((path) => shownPath(path, device.platform)).join(", ")}
          </small>
        </div>
      )}
      <DayStrip history={history} nowMs={nowMs} />
      <div className="job-last">
        {latest ? (
          <>
            <StateMark state={shownState(latest)} />
            <small>{ago(latest.finishedAt ?? latest.startedAt, nowMs)}</small>
          </>
        ) : (
          !running && <small>{text("job.never")}</small>
        )}
      </div>
      <div className="job-actions">
        {/* Who looks for yesterday's file looks here first. An image goes back as a whole. */}
        {newest !== null && (
          <Link to={snapshotAddress(newest, null)} className="button quiet files">
            <Icon name="restore" />
            {text(job.image ? "image.restore" : "job.files")}
          </Link>
        )}
        {running ? (
          <Progress run={running} platform={device.platform} reload={reload} />
        ) : (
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
    </li>
  );
}

/** The newest backup files can be taken back from, or `null` when there is none. */
export function newestRestorable(runs: { id: number; startedAt: number; restorable: boolean }[]) {
  const usable = runs.filter(({ restorable }) => restorable);
  if (usable.length === 0) return null;
  return usable.reduce((newest, run) => (run.startedAt > newest.startedAt ? run : newest)).id;
}

interface ProgressProps {
  run: Run;
  platform: Platform;
  reload: () => Promise<void>;
}

/** What a run did so far: files, or for an image how much of its source it has read. */
function progressText({ image, stats }: Run) {
  return image
    ? text("progress.image", { read: bytes(stats.bytesRead), size: bytes(stats.bytes) })
    : text("progress", { files: count(stats.files), size: bytes(stats.bytes) });
}

export function Progress({ run, platform, reload }: ProgressProps) {
  const { error, send } = useSending();
  const [cancelled, setCancelled] = useState(false);
  const cancel = async () => {
    const answer = await send(() => cancelRun(run.id));
    if (answer?.ok) setCancelled(true);
    await reload();
  };
  return (
    <div className="progress">
      <progress aria-label={text("state.running")} />
      <small>{progressText(run)}</small>
      <small className="path">
        {run.currentPath === null ? "" : shownPath(run.currentPath, platform)}
      </small>
      <button type="button" className="quiet" disabled={cancelled} onClick={() => void cancel()}>
        {text(cancelled ? "run.cancelling" : "cancel")}
      </button>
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
}

const ASK_AGAIN_MS = 1500;

/** Orders a backup and says what it waits for until it begins. */
export function StartButton(props: StartButtonProps) {
  const { job, device, waiting, busy, hasBackup, reload } = props;
  const { sending, error, send } = useSending();
  const [order, setOrder] = useState<number | null>(null);
  const [refused, setRefused] = useState(false);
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
      const waits = status.ok ? status.value.result === null : status.error === "unreachable";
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
  };
  const withdraw = async (id: number) => {
    withdrawn.current = id;
    await send(() => cancelCommand(id));
    await reload();
    setOrder(null);
  };
  const reason = !device.online
    ? "run.waits"
    : busy || waiting?.taken
      ? "run.queued"
      : "run.ordered";

  return (
    <div className="start-run">
      {open === null ? (
        <>
          {/* Calm beside every job; the page keeps one main button. The job's own kind, or a full
              one before there is any backup to build on. An image is always read whole. */}
          <button
            type="button"
            className="quiet"
            disabled={sending}
            onClick={() => void start(hasBackup && !job.image ? job.method : "full")}
          >
            {text("run.start")}
          </button>
          {hasBackup && !job.image && (
            <MoreMenu label={text("run.more", { job: job.name })}>
              <button
                type="button"
                className="plain"
                disabled={sending}
                onClick={() => void start("full")}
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
      <ErrorText error={error} />
    </div>
  );
}

interface MoreMenuProps {
  label: string;
  children: ReactNode;
}

/** A few more things to do, folded behind a button with three dots. Choosing one folds it. */
function MoreMenu({ label, children }: MoreMenuProps) {
  const menu = useRef<HTMLDetailsElement>(null);
  const [open, setOpen] = useState(false);
  // A click anywhere else folds it again, as any menu does.
  useEffect(() => {
    if (!open) return;
    const outside = (event: PointerEvent) => {
      if (event.target instanceof Node && !menu.current?.contains(event.target)) setOpen(false);
    };
    document.addEventListener("pointerdown", outside);
    return () => {
      document.removeEventListener("pointerdown", outside);
    };
  }, [open]);
  const fold = () => {
    setOpen(false);
    menu.current?.querySelector("summary")?.focus();
  };
  return (
    <details
      ref={menu}
      className="more-menu"
      open={open}
      onToggle={(event) => {
        setOpen(event.currentTarget.open);
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape" && open) {
          event.preventDefault();
          fold();
        }
      }}
    >
      <summary aria-label={label} title={label}>
        <Icon name="more" />
      </summary>
      <div className="more-items" onClick={fold}>
        {children}
      </div>
    </details>
  );
}
