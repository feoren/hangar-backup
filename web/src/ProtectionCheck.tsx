// What protects the backups beyond making them: a short list of what is done and what is still
// open, each open point with the way to it. Only for the admin, who can do something about it.

import { useRef, useState } from "react";

import type { Answer, Device, ErrorCode, Job } from "./api";
import { serverNow } from "./calendar";
import { fetchDrill, isDrilled, type Drill } from "./drill";
import { fetchTrials, isOvertaken, trialOutcome, type TrialStatus } from "./ease";
import { Icon } from "./Icon";
import type { Everything } from "./Overview";
import { Link } from "./router";
import { StateIcon } from "./RunParts";
import { remember, remembered } from "./stored";
import { cardAddress } from "./settingsCards";
import { text } from "./text";
import { useLoaded } from "./useLoaded";
import {
  fetchCopy,
  fetchNotices,
  fetchSecondFactor,
  type CopyStatus,
  type Damage,
  type NoticeSettings,
} from "./watch";

type PointName = "key" | "notices" | "copy" | "factor" | "jobs" | "trial" | "drill";

export interface Point {
  name: PointName;
  /** `unknown` when the server did not say: nothing counts as done because an answer is missing. */
  state: "done" | "open" | "unknown";
  /** What it is good for or what is missing, while it is open. */
  hint: string;
  /** Where it gets done. */
  to: string;
}

/** What the server says of itself; `null` for an answer that did not come. */
export interface Watched {
  notices: NoticeSettings | null;
  copy: CopyStatus | null;
  factor: { enabled: boolean } | null;
  trials: TrialStatus | null;
  /** Not there from a server that does not know it: then it is no point at all. */
  drill?: Drill | null;
}

const stateOf = (known: boolean, done: boolean) => (known ? (done ? "done" : "open") : "unknown");

/** Whether a job makes backups by itself. A paused one or one held since a move does not. */
const runsByItself = ({ enabled, held, schedules, onConnect }: Job) =>
  enabled && held === undefined && (schedules.length > 0 || Boolean(onConnect));

function noticesPoint(notices: NoticeSettings | null): Point {
  // A channel that never hears of a failed backup tells nothing that matters.
  const told = notices?.channels.length !== 0 && notices?.events.includes("backup_failed");
  return {
    name: "notices",
    state: stateOf(notices !== null, told === true),
    hint: text("protect.notices.hint"),
    to: cardAddress("notices"),
  };
}

function copyPoint(copy: CopyStatus | null): Point {
  const isSetUp = copy !== null && copy.settings.target !== null;
  return {
    name: "copy",
    state: stateOf(copy !== null, isSetUp && copy.completeAt !== null && copy.error === null),
    hint: text(isSetUp ? "protect.copy.unfinished" : "protect.copy.hint"),
    to: cardAddress("copy"),
  };
}

/** `null` while every computer is detached: there is none to back up. */
function jobsPoint(devices: Device[], jobs: Job[]): Point | null {
  const active = devices.filter(({ detached }) => !detached);
  const of = (device: Device) => jobs.filter(({ deviceId }) => deviceId === device.id);
  const without = active.filter((device) => !of(device).some(runsByItself));
  const [first] = without;
  if (active.length === 0) return null;
  const address = first ? `/devices/${String(first.id)}` : "/";
  return {
    name: "jobs",
    state: first ? "open" : "done",
    hint: text("protect.jobs.hint", { names: without.map(({ name }) => name).join(", ") }),
    to: first && of(first).length === 0 ? `${address}/new-job` : address,
  };
}

function trialPoint(trials: TrialStatus | null, jobs: Job[], damage: Damage): Point {
  // The trials of jobs that are gone say nothing about those that are left.
  const known = trials?.jobs.filter(({ jobId }) => jobs.some(({ id }) => id === jobId)) ?? [];
  const wrong = known.find((trial) => trialOutcome(trial) === "wrong");
  const good = known.some((trial) => trialOutcome(trial) === "good" && !isOvertaken(trial, damage));
  return {
    name: "trial",
    state: stateOf(trials !== null, good && wrong === undefined),
    hint: text(wrong ? "health.why.trial" : "protect.trial.hint"),
    to: wrong ? `/jobs/${String(wrong.jobId)}` : cardAddress("trials"),
  };
}

function drillPoint(drill: Drill | null): Point {
  return {
    name: "drill",
    // Whoever wants no reminder is not asked again here either.
    state: stateOf(
      drill !== null,
      drill !== null && (drill.everyDays === null || isDrilled(drill, serverNow())),
    ),
    hint: text(drill?.lastAt === null ? "drill.hint" : "drill.hint.due"),
    to: "/drill",
  };
}

type Known = Pick<Everything, "devices" | "jobs" | "damage"> & { keySaved: boolean };

/** Every point in the order it matters. */
export function pointsOf({ devices, jobs, damage, keySaved }: Known, watched: Watched): Point[] {
  const { notices, copy, factor, trials, drill } = watched;
  const jobsNow = jobsPoint(devices, jobs);
  return [
    {
      name: "key",
      state: stateOf(true, keySaved),
      hint: text("protect.key.hint"),
      to: cardAddress("key"),
    },
    ...(jobsNow ? [jobsNow] : []),
    noticesPoint(notices),
    copyPoint(copy),
    trialPoint(trials, jobs, damage),
    {
      name: "factor",
      state: stateOf(factor !== null, factor?.enabled === true),
      hint: text("protect.factor.hint"),
      to: cardAddress("second-factor"),
    },
    ...(drill === undefined ? [] : [drillPoint(drill)]),
  ];
}

const NAMES = {
  key: "key",
  notices: "notices",
  copy: "copy2",
  factor: "factor",
  jobs: "protect.jobs",
  trial: "trial",
  drill: "drill",
} as const;

const given = <T,>(answer: Answer<T>) => (answer.ok ? answer.value : null);

/** One answer that fails leaves its own point open to question, not the others. */
async function fetchWatched(): Promise<
  { ok: true; value: Watched } | { ok: false; error: ErrorCode }
> {
  const [notices, copy, factor, trials, drill] = await Promise.all([
    fetchNotices(),
    fetchCopy(),
    fetchSecondFactor(),
    fetchTrials(),
    fetchDrill(),
  ]);
  return {
    ok: true,
    value: {
      notices: given(notices),
      copy: given(copy),
      factor: given(factor),
      trials: given(trials),
      ...((drill.ok || drill.error !== "not_found") && { drill: given(drill) }),
    },
  };
}

const REFRESH_MS = 30_000;

/** What is remembered while the list is hidden, followed by the points that were open then. */
const HIDDEN = "hidden";

export function ProtectionCheck(known: Known) {
  const { value: watched } = useLoaded(fetchWatched, REFRESH_MS);
  const [kept, setKept] = useState(() => remembered("protection")?.split(",") ?? []);
  const part = useRef<HTMLDivElement>(null);
  const keep = (next: string[]) => {
    remember("protection", next.join());
    setKept(next);
    // The button that was pressed goes with this.
    part.current?.focus();
  };
  if (!watched) return null;
  return (
    <div ref={part} tabIndex={-1} className="protection">
      <Points points={pointsOf(known, watched)} kept={kept} keep={keep} />
    </div>
  );
}

interface PointsProps {
  points: Point[];
  kept: string[];
  keep: (next: string[]) => void;
}

function Points({ points, kept, keep }: PointsProps) {
  const open = points.filter(({ state }) => state === "open");
  const allDone = points.every(({ state }) => state === "done");
  // Hidden is what was seen: something that opens later shows the list again.
  const isHidden = kept.includes(HIDDEN) && open.every(({ name }) => kept.includes(name));
  if (isHidden) {
    return (
      <button
        type="button"
        className="plain protect-show"
        onClick={() => {
          keep([]);
        }}
      >
        <Icon name="check" />
        {text("protect.show")}
      </button>
    );
  }
  const hideButton = (
    <button
      type="button"
      className="plain"
      onClick={() => {
        keep([HIDDEN, ...open.map(({ name }) => name)]);
      }}
    >
      {text("protect.hide")}
    </button>
  );
  if (allDone) {
    return (
      <div className="protect-good">
        <Icon name="check" />
        <p>{text("protect.good")}</p>
        {hideButton}
      </div>
    );
  }
  const done = points.filter(({ state }) => state === "done");
  return (
    <section className="card protect" aria-labelledby="protect">
      <header>
        <h2 id="protect">{text("protect")}</h2>
        <small>{text("protect.count", { done: done.length, all: points.length })}</small>
        {hideButton}
      </header>
      <ul>
        {points
          .filter(({ state }) => state !== "done")
          .map((point) => (
            <PointLine key={point.name} {...point} />
          ))}
      </ul>
      {done.length > 0 && (
        <details>
          <summary>
            {text("protect.done")}: {done.length}
          </summary>
          <ul>
            {done.map((point) => (
              <PointLine key={point.name} {...point} />
            ))}
          </ul>
        </details>
      )}
    </section>
  );
}

const SIGNS = { done: "succeeded", open: "noted", unknown: "cancelled" } as const;

function PointLine({ name, state, hint, to }: Point) {
  const label = text(NAMES[name]);
  return (
    <li data-point={state}>
      <StateIcon state={SIGNS[state]} />
      <div>
        {state === "open" ? <Link to={to}>{label}</Link> : <span>{label}</span>}
        <span className="unseen">: {text(`protect.${state}`)}</span>
        {state === "open" && <small>{hint}</small>}
        {state === "unknown" && <small aria-hidden="true">{text("protect.unknown")}</small>}
      </div>
    </li>
  );
}
