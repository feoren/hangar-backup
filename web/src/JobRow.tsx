import { useEffect, useRef, useState } from "react";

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
import type { Everything } from "./Overview";
import { shownPath } from "./paths";
import { Link } from "./router";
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
  return (
    <li className={alone ? "job alone" : "job"}>
      {!alone && (
        <div className="job-name">
          <Link to={`/jobs/${String(job.id)}`}>{job.name}</Link>
          <small>{job.paths.map((path) => shownPath(path, device.platform)).join(", ")}</small>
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
    </li>
  );
}

interface ProgressProps {
  run: Run;
  platform: Platform;
  reload: () => Promise<void>;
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
      <small>
        {text("progress", { files: count(run.stats.files), size: bytes(run.stats.bytes) })}
      </small>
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
  const [kind, setKind] = useState<Kind>(hasBackup ? job.method : "full");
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

  const start = async () => {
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
          <select
            aria-label={text("kind")}
            value={kind}
            onChange={(event) => {
              setKind(event.target.value === job.method ? job.method : "full");
            }}
          >
            {(["full", job.method] as const).map((known) => (
              <option key={known} value={known}>
                {text(`kind.${known}`)}
              </option>
            ))}
          </select>
          {/* Calm beside every job; the page keeps one main button. */}
          <button type="button" className="quiet" disabled={sending} onClick={() => void start()}>
            {text("run.start")}
          </button>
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
