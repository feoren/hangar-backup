// Whether files really come back: the device restores a few of them, compares and deletes them
// again. The result beside the job and the setting beside the check of the store.

import { useEffect, useRef, useState } from "react";

import {
  cancelCommand,
  fetchCommand,
  fetchJobs,
  isLostOnTheWay,
  type Device,
  type CommandResult,
  type Job,
} from "./api";
import { serverNow } from "./calendar";
import {
  fetchTrials,
  isOvertaken,
  saveTrials,
  startTrial,
  trialOutcome,
  wrongTrials,
  type TrialResult,
} from "./ease";
import { ago, bytes, count } from "./format";
import { Icon } from "./Icon";
import { Why, type Reason } from "./reason";
import { Link } from "./router";
import { cardAddress } from "./settingsCards";
import { text } from "./text";
import { ErrorText, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";
import { fetchDamage, type Damage } from "./watch";

const ASK_AGAIN_MS = 1500;
const REFRESH_MS = 15_000;
const PLANS = [7, 30, 90] as const;

type Refused = Extract<CommandResult, { result: "failed" }>;

interface TrialProps {
  job: Job;
  device: Device;
  /** Before the first backup there is nothing to try. */
  hasBackup: boolean;
  /** What was found damaged, when it concerns a backup of this job. */
  damage?: Damage | null;
}

/** How the last trial of a job went, with the button for one right now. */
export function Trial({ job, device, hasBackup, damage = null }: TrialProps) {
  const { value, error, reload } = useLoaded(fetchTrials, REFRESH_MS);
  const { sending, error: failed, send } = useSending();
  const [order, setOrder] = useState<number | null>(null);
  /** Why the device did not do it, when there is no result to say so. */
  const [refused, setRefused] = useState<Refused | null>(null);

  useEffect(() => {
    if (order === null) return;
    let current = true;
    let timer: ReturnType<typeof setTimeout>;
    const ask = async () => {
      const status = await fetchCommand(order);
      if (!current) return;
      const waits = status.ok ? status.value.result === null : isLostOnTheWay(status.error);
      if (waits) {
        timer = setTimeout(() => void ask(), ASK_AGAIN_MS);
        return;
      }
      const result = status.ok ? status.value.result : null;
      await reload();
      setRefused(result?.result === "failed" ? result : null);
      setOrder(null);
    };
    timer = setTimeout(() => void ask(), ASK_AGAIN_MS);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [order, reload]);

  const again = useRef<HTMLButtonElement>(null);

  // A server that knows no trials.
  if (error === "not_found") return null;
  const last = value?.jobs.find(({ jobId }) => jobId === job.id);
  const start = async () => {
    if (order !== null) return;
    setRefused(null);
    const answer = await send(() => startTrial(job.id));
    if (answer?.ok) setOrder(answer.value.id);
  };
  return (
    <section className="card trial" aria-labelledby="trial">
      <header>
        <h2 id="trial">
          <Icon name="check" />
          {text("trial")}
        </h2>
        {device.canTry && hasBackup && (
          // Not `disabled` while one runs: the focus would be lost with it.
          <button
            ref={again}
            type="button"
            className="quiet"
            aria-disabled={sending || order !== null}
            onClick={() => void start()}
          >
            {text("check.start")}
          </button>
        )}
      </header>
      {!value && <Waiting error={error} retry={reload} />}
      {value && (
        <div role="status" className="setting-state">
          {last ? (
            <Result
              last={last}
              planned={value.everyDays !== null}
              overtaken={damage !== null && isOvertaken(last, damage)}
            />
          ) : (
            <p className="muted">
              {text(
                !hasBackup ? "trial.after_first" : device.canTry ? "trial.never" : "trial.what",
              )}
            </p>
          )}
          {refused !== null && (!last || trialOutcome(last) !== "untried") && (
            <Untried {...refused} planned={value.everyDays !== null} />
          )}
          {order !== null && (
            <div className="trial-running">
              <progress aria-label={text("trial")} />
              <small>
                {text(
                  !device.online
                    ? "run.waits"
                    : device.pause
                      ? "pause.waits.open"
                      : "trial.running",
                )}
              </small>
            </div>
          )}
        </div>
      )}
      {order !== null && (
        <div className="actions at-start">
          <button
            type="button"
            className="quiet"
            disabled={sending}
            onClick={() => {
              again.current?.focus();
              void send(() => cancelCommand(order));
            }}
          >
            {text("cancel")}
          </button>
        </div>
      )}
      {!device.canTry && <p className="muted">{text("limits.unsupported")}</p>}
      <div role="alert">
        {failed === "unsupported" ? (
          <p className="error">{text("limits.unsupported")}</p>
        ) : (
          <ErrorText error={failed} />
        )}
      </div>
    </section>
  );
}

interface ResultProps {
  last: TrialResult;
  /** Whether the server tries again by itself. */
  planned: boolean;
  /** Damage was found since: a good trial then is no reassurance, only a fact. */
  overtaken: boolean;
}

function Result({ last, planned, overtaken }: ResultProps) {
  const outcome = trialOutcome(last);
  if (outcome === "nothing") return <p className="muted">{text("trial.nothing")}</p>;
  if (outcome === "untried")
    return <Untried message={last.message ?? ""} reason={last.reason} planned={planned} />;
  const facts = [
    text("check.facts", {
      when: ago(last.finishedAt, serverNow()),
      size: bytes(last.bytes),
    }),
    text("browse.files.some", { count: count(last.files) }),
  ].join(", ");
  if (outcome === "good") {
    return (
      <>
        {!overtaken && <p className="ok-line">{text("trial.good")}</p>}
        <p className="muted">{facts}</p>
      </>
    );
  }
  return (
    <div className="notice">
      <p>
        <strong>{text("trial.failed", { count: count(last.failed) })}</strong>
      </p>
      <p>{facts}</p>
      {last.message !== null && (
        <p>
          <Why reason={last.reason} message={last.message} />
        </p>
      )}
      <p>
        {text("trial.next")} <Link to={cardAddress("trials")}>{text("nav.settings")}</Link>
      </p>
    </div>
  );
}

interface UntriedProps {
  message: string;
  reason?: Reason | undefined;
  planned: boolean;
}

/** The device had no room or was busy. No warning: nothing is known to be wrong. */
function Untried({ message, reason, planned }: UntriedProps) {
  return (
    <>
      {reason?.code !== "trial_not_possible" && <p>{text("trial.untried")}</p>}
      <p className="muted">
        <Why reason={reason} message={message} />
      </p>
      <p className="muted">{text(planned ? "trial.untried.next" : "trial.untried.later")}</p>
    </>
  );
}

/** How often every job proves by itself that it restores. */
export function TrialPlan() {
  const { value, error, reload } = useLoaded(fetchTrials, REFRESH_MS);
  const { value: jobs } = useLoaded(fetchJobs, REFRESH_MS);
  const { value: damage } = useLoaded(fetchDamage, REFRESH_MS);
  const { sending, error: failed, send } = useSending();
  if (error === "not_found") return null;
  const known = value?.everyDays ?? null;
  const plans = [...new Set([...PLANS, ...(known === null ? [] : [known])])].sort(
    (one, other) => one - other,
  );
  const troubles = wrongTrials(value);
  const good = value?.jobs.filter((trial) => trialOutcome(trial) === "good") ?? [];
  const allGood = good.length > 0 && damage && !good.some((trial) => isOvertaken(trial, damage));
  return (
    <section className="settings card" aria-labelledby="trials">
      <h3 id="trials">
        <Icon name="restore" />
        {text("trials")}
      </h3>
      <p>{text("trial.what")}</p>
      {!value && <Waiting error={error} retry={reload} />}
      {value && (
        <>
          {troubles.length > 0 ? (
            <div className="notice setting-state">
              <p>
                <strong>{text("trials.trouble")}</strong>
              </p>
              <ul>
                {troubles.map(({ jobId }) => (
                  <li key={jobId}>
                    <Link to={`/jobs/${String(jobId)}`}>
                      {jobs?.find(({ id }) => id === jobId)?.name ?? text("job")}
                    </Link>
                  </li>
                ))}
              </ul>
            </div>
          ) : (
            allGood && <p className="ok-line">{text("trials.good")}</p>
          )}
          <div className="setting-line">
            <div className="field">
              <label htmlFor="trial-plan">{text("check.plan")}</label>
              <select
                id="trial-plan"
                value={known ?? ""}
                disabled={sending}
                onChange={(event) => {
                  const days = event.target.value === "" ? null : Number(event.target.value);
                  void send(() => saveTrials(days)).then(reload);
                }}
              >
                {plans.map((days) => (
                  <option key={days} value={days}>
                    {text("check.every", { count: count(days) })}
                  </option>
                ))}
                <option value="">{text("plan.manual")}</option>
              </select>
            </div>
          </div>
        </>
      )}
      <div role="alert">
        <ErrorText error={failed} />
      </div>
    </section>
  );
}
