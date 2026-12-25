// How runs are shown everywhere: their state, what they did, and the strip of the last days.

import type { ReactNode } from "react";

import type { DiskId, PastRun, Run, RunState, RunStats, Warning } from "./api";
import { bytes, count, date } from "./format";
import type { MessageKey } from "./i18n";
import { plain } from "./paths";
import { Why } from "./reason";
import { useRights } from "./rights";
import { text } from "./text";

/**
 * A backup that ended well and was deleted since is none any more. `noted` is one with every file
 * in it, where only the script after it failed. `held` waits for the end of a pause, and
 * `postponed` ended for one and is made again after it.
 */
type ShownState = RunState | "removed" | "damaged" | "noted" | "held" | "postponed";

interface Shown {
  state: RunState;
  restorable: boolean;
  damaged?: true;
  held?: true;
  postponed?: true;
  /** What a list says of a run, and what the run says of itself. */
  filesSkipped?: number;
  stats?: RunStats;
}

export function shownState(run: Shown): ShownState {
  if (run.restorable && run.damaged) return "damaged";
  if (run.state === "running" && run.held) return "held";
  if (run.state === "failed" && run.postponed) return "postponed";
  const ended = run.state === "succeeded" || run.state === "warnings";
  if (ended && !run.restorable) return "removed";
  return run.state === "warnings" && (run.filesSkipped ?? run.stats?.filesSkipped) === 0
    ? "noted"
    : run.state;
}

/** Shape and color, so the state can be told without either. */
const MARKS: Record<ShownState, string> = {
  running: "M8 2a6 6 0 1 0 6 6",
  succeeded: "M3 8.5 6.5 12 13 4.5",
  noted: "M8 2a6 6 0 1 0 .01 0ZM8 7.5V11M8 5v.2",
  warnings: "M8 2 15 14H1ZM8 6.5v3.5M8 12v.5",
  failed: "M4 4l8 8M12 4l-8 8",
  cancelled: "M3 8h10",
  removed: "M3 8h10",
  damaged: "M8 2 15 14H1ZM8 6.5v3.5M8 12v.5",
  held: "M5.5 3.5v9M10.5 3.5v9",
  postponed: "M8 2a6 6 0 1 0 .01 0ZM8 5v3.2l2 1.3",
};

/** The sign alone; whatever stands beside it has to name the state. */
export function StateIcon({ state, size = 16 }: { state: ShownState; size?: number }) {
  return (
    <svg viewBox="0 0 16 16" width={size} height={size} aria-hidden="true">
      <path d={MARKS[state]} />
    </svg>
  );
}

/** `label` says it in other words where the usual one does not fit. */
export function StateMark({ state, label }: { state: ShownState; label?: string }) {
  return (
    <span className="state" data-state={state}>
      <StateIcon state={state} />
      {label ?? text(`state.${state}`)}
    </span>
  );
}

/** What it means that a backup is damaged, and what to do. */
export function DamagedBackup() {
  const { manage } = useRights();
  return (
    <div className="notice damaged">
      <p>
        <strong>{text("damaged.backup")}</strong>
      </p>
      <p>{text(manage ? "damaged.next" : "damaged.tell")}</p>
    </div>
  );
}

/** What a run did. An image has no files to count: its size, what was read and what was new. */
export function RunFacts({ run }: { run: Run }) {
  const sizes: [MessageKey, string][] = [
    ["stats.size", bytes(run.stats.bytes)],
    ["stats.read", bytes(run.stats.bytesRead)],
    ["stats.uploaded", bytes(run.stats.bytesUploaded)],
  ];
  const facts: [MessageKey, string][] = run.image
    ? sizes
    : [
        ["stats.files", count(run.stats.files)],
        ...sizes,
        ["stats.skipped", count(run.stats.filesSkipped)],
      ];
  return (
    <dl className="facts">
      {facts.map(([key, value]) => (
        <div key={key}>
          <dt>{text(key)}</dt>
          <dd>{value}</dd>
        </div>
      ))}
    </dl>
  );
}

interface WarningsProps {
  warnings: Warning[];
  shown: (path: string) => string;
  /** What to do about one of them. */
  action?: ((warning: Warning) => ReactNode) | undefined;
}

export function Warnings({ warnings, shown, action }: WarningsProps) {
  return (
    <ul className="warnings">
      {warnings.map((warning, index) => (
        <li key={index}>
          <code>{shown(warning.path)}</code>
          <span>
            <Why reason={warning.reason} message={warning.message} />
          </span>
          {action && <div className="warning-action">{action(warning)}</div>}
        </li>
      ))}
    </ul>
  );
}

const DAYS = 30;

export interface Day {
  /** Midnight of the day, where the reader is. */
  startMs: number;
  /** The best backup of the day, or the failed try when there is none. */
  run: PastRun | null;
}

const RANK: Record<ShownState, number> = {
  running: 0,
  held: 0,
  postponed: 1,
  removed: 1,
  cancelled: 1,
  failed: 2,
  damaged: 3,
  warnings: 4,
  noted: 5,
  succeeded: 6,
};
const worth = (run: PastRun) => RANK[shownState(run)] * 2 + (run.kind === "full" ? 1 : 0);

/** The last days, oldest first. */
export function lastDays(history: PastRun[], nowMs: number): Day[] {
  const now = new Date(nowMs);
  const start = (ago: number) =>
    new Date(now.getFullYear(), now.getMonth(), now.getDate() - ago).getTime();
  return Array.from({ length: DAYS }, (_, index) => {
    const ago = DAYS - 1 - index;
    const [from, to] = [start(ago), start(ago - 1)];
    const best = history
      .filter((run) => run.startedAt * 1000 >= from && run.startedAt * 1000 < to)
      .reduce<PastRun | null>(
        (best, run) => (best && worth(best) >= worth(run) ? best : run),
        null,
      );
    return { startMs: from, run: best };
  });
}

interface DayStripProps {
  history: PastRun[];
  nowMs: number;
}

/** One bar a day: full backups are tall, the others short, a day without one stays a dot. */
export function DayStrip({ history, nowMs }: DayStripProps) {
  const days = lastDays(history, nowMs);
  const covered = days.filter(({ run }) => run?.restorable && !run.damaged).length;
  return (
    <div
      className="strip"
      role="img"
      aria-label={text("strip", { days: count(covered), all: count(DAYS) })}
    >
      {days.map(({ startMs, run }) => (
        <span
          key={startMs}
          data-state={run ? shownState(run) : undefined}
          data-kind={run?.kind}
          title={
            run
              ? `${date(startMs)}: ${text(`kind.${run.kind}`)}, ${text(`state.${shownState(run)}`)}`
              : `${date(startMs)}: ${text("strip.none")}`
          }
        />
      ))}
    </div>
  );
}

/** The disk a boot stick wrote to. What a disk says about itself is only ever shown as text. */
export function TargetDisk({ disk }: { disk: DiskId }) {
  return (
    <small className="target-disk">
      {text("restore.disk", { size: bytes(disk.bytes), serial: plain(disk.serial.trim()) })}
    </small>
  );
}
