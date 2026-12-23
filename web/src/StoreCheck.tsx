import { useCallback } from "react";

import { fetchRun, type Answer, type Run } from "./api";
import { serverNow } from "./calendar";
import { ago, bytes, count, dateTime, share } from "./format";
import { Icon } from "./Icon";
import { Link } from "./router";
import { text } from "./text";
import { ErrorText, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";
import { fetchCheck, saveCheck, startCheck, type CheckResult, type Progress } from "./watch";

const REFRESH_MS = 3000;
const PLANS = [7, 30, 90] as const;

/** How far something is that goes through all stored data. */
export function StoreProgress({ progress, label }: { progress: Progress; label: string }) {
  const { checked, total } = progress;
  return (
    <div className="store-progress" role="status">
      <progress max={Math.max(1, total)} value={checked} aria-label={label} />
      <small>
        {label} {total > 0 && share(checked / total)}
      </small>
    </div>
  );
}

/** Reads what is stored again and again, so damage shows before the day it is needed. */
export function StoreCheck() {
  const { value, error, reload } = useLoaded(fetchCheck, REFRESH_MS);
  const { sending, error: failed, send } = useSending();
  if (error === "not_found") return null;
  const known = value?.everyDays ?? null;
  const plans =
    known === null || PLANS.some((plan) => plan === known)
      ? [...PLANS]
      : [...PLANS, known].sort((one, other) => one - other);
  return (
    <section className="settings card" aria-labelledby="check">
      <h3 id="check">
        <Icon name="check" />
        {text("check")}
      </h3>
      <p>{text("check.text")}</p>
      {!value && <Waiting error={error} retry={reload} />}
      {value && (
        <>
          {value.last ? (
            <Result last={value.last} />
          ) : (
            <p className="muted">{text("check.never")}</p>
          )}
          {value.running && (
            <StoreProgress progress={value.running} label={text("check.running")} />
          )}
          <div className="setting-line">
            <div className="field">
              <label htmlFor="check-plan">{text("check.plan")}</label>
              <select
                id="check-plan"
                value={known ?? ""}
                disabled={sending}
                onChange={(event) => {
                  const days = event.target.value === "" ? null : Number(event.target.value);
                  void send(() => saveCheck(days)).then(reload);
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
            <button
              type="button"
              className="quiet"
              disabled={sending || value.running !== null}
              onClick={() => void send(startCheck).then(reload)}
            >
              {text("check.start")}
            </button>
          </div>
        </>
      )}
      <div role="alert">
        <ErrorText error={failed} />
      </div>
    </section>
  );
}

function Result({ last }: { last: CheckResult }) {
  const when = ago(last.finishedAt, serverNow());
  const facts = text("check.facts", { when, size: bytes(last.bytes) });
  const repaired = last.repaired > 0 && (
    <p>{text("check.repaired", { count: count(last.repaired) })}</p>
  );
  if (last.damaged === 0) {
    return (
      <div className="setting-state">
        <p className="ok-line">{text("check.good")}</p>
        <p className="muted">{facts}</p>
        {repaired}
      </div>
    );
  }
  return (
    <div className="notice setting-state">
      <p>
        <strong>{text("check.damaged", { count: count(last.damaged) })}</strong>
      </p>
      <p>{facts}</p>
      {repaired}
      {last.snapshots.length > 0 && (
        <>
          <p>{text("check.damaged.backups")}</p>
          <Damaged ids={last.snapshots.slice(0, SHOWN)} />
          {last.snapshots.length > SHOWN && (
            <p>{text("warnings.more", { count: count(last.snapshots.length - SHOWN) })}</p>
          )}
        </>
      )}
      <p>{text("check.damaged.next")}</p>
    </div>
  );
}

/** So many damaged backups are named; the rest is only counted. */
const SHOWN = 5;

function Damaged({ ids }: { ids: number[] }) {
  const all = ids.join();
  const load = useCallback(async (): Promise<Answer<Run[]>> => {
    const runs = await Promise.all(all.split(",").map((id) => fetchRun(Number(id))));
    // One that is gone since needs no name.
    return { ok: true, value: runs.flatMap((run) => (run.ok ? [run.value] : [])) };
  }, [all]);
  const { value } = useLoaded(load, null);
  return (
    <ul>
      {value?.map((run) => (
        <li key={run.id}>
          <Link to={`/runs/${String(run.id)}`}>
            {run.jobName}, {dateTime(run.startedAt * 1000)}
          </Link>
        </li>
      ))}
    </ul>
  );
}
