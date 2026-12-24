import { useState, type SubmitEvent } from "react";

import { serverNow } from "./calendar";
import { date } from "./format";
import { Icon } from "./Icon";
import { fetchLock, MAX_LOCK_DAYS, setLock, withdrawLowering, type LockStatus } from "./people";
import { text } from "./text";
import { Confirm, ErrorText, Field, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

const REFRESH_MS = 10_000;
const DAY_MS = 86_400_000;
/** What is suggested where it is off: long enough to notice an attack, short enough for the disk. */
const SUGGESTED_DAYS = 14;

const allDays = (days: number) => text("lock.days", { count: days });

/** How long no backup can be deleted, by nobody. Asks before it gets longer: that cannot be taken
 * back at once. */
export function LockPeriod() {
  const { value, error, reload } = useLoaded(fetchLock, REFRESH_MS);
  return (
    <section className="settings card" aria-labelledby="lock-period">
      <h3 id="lock-period">
        <Icon name="lock" />
        {text("lock")}
      </h3>
      <p>{text("lock.text")}</p>
      {value ? <Period lock={value} reload={reload} /> : <Waiting error={error} retry={reload} />}
      <p className="muted">{text("lock.disk")}</p>
    </section>
  );
}

interface PeriodProps {
  lock: LockStatus;
  reload: () => Promise<void>;
}

/** What is asked before it is sent: another number of days, or `null` to turn it off. */
interface Asked {
  days: number | null;
}

function Period({ lock, reload }: PeriodProps) {
  const { days, lowering, locked } = lock;
  const [typed, setTyped] = useState<string | null>(null);
  const [asked, setAsked] = useState<Asked | null>(null);
  const { sending, error, send } = useSending();
  const said = typed ?? String(days ?? SUGGESTED_DAYS);
  const wanted = /^\s*\d+\s*$/.test(said) ? Number(said) : 0;
  const valid = wanted >= 1 && wanted <= MAX_LOCK_DAYS;
  const same = wanted === days;
  const submit = (event: SubmitEvent) => {
    event.preventDefault();
    if (valid && !same) setAsked({ days: wanted });
  };
  return (
    <>
      {days !== null && (
        <div className="setting-state">
          <p className="ok-line">{text("lock.on", { days: allDays(days) })}</p>
          <p className="muted">{text("lock.locked", { count: locked })}</p>
        </div>
      )}
      {lowering !== null && days !== null && (
        <div className="notice banner still">
          <div className="held-text">
            <p role="status">
              {lowering.days === null
                ? text("lock.off_from", { when: date(lowering.from * 1000) })
                : text("lock.lower_from", {
                    when: date(lowering.from * 1000),
                    days: allDays(lowering.days),
                  })}
            </p>
          </div>
          <button
            type="button"
            className="quiet"
            disabled={sending}
            onClick={() => void send(withdrawLowering).then(reload)}
          >
            {text("lock.withdraw")}
          </button>
        </div>
      )}
      <div role="alert">
        <ErrorText error={error} />
      </div>
      <form className="lock-form" onSubmit={submit}>
        <Field
          label={text("lock.field")}
          type="text"
          inputMode="numeric"
          autoComplete="off"
          maxLength={3}
          value={said}
          change={setTyped}
          problem={valid || said.trim() === "" ? undefined : text("error.lock")}
          required
        />
        <div className="actions at-start">
          <button type="submit" className="quiet" disabled={!valid || same}>
            {text(days === null ? "lock.start" : "lock.change")}
          </button>
          {/* Asked for already: nothing more to turn off. */}
          {days !== null && lowering?.days !== null && (
            <button
              type="button"
              className="quiet danger-text"
              onClick={() => {
                setAsked({ days: null });
              }}
            >
              {text("switch_off")}
            </button>
          )}
        </div>
      </form>
      {asked && (
        <Question
          present={days}
          wanted={asked.days}
          close={() => {
            setAsked(null);
          }}
          done={() => {
            setAsked(null);
            setTyped(null);
            void reload();
          }}
        />
      )}
    </>
  );
}

interface QuestionProps {
  present: number | null;
  wanted: number | null;
  close: () => void;
  done: () => void;
}

function Question({ present, wanted, close, done }: QuestionProps) {
  const request = () => setLock(wanted);
  if (wanted !== null && (present === null || wanted > present)) {
    return (
      <Confirm
        title={text(present === null ? "lock.start.title" : "lock.raise.title", {
          days: allDays(wanted),
        })}
        action={text(present === null ? "lock.start" : "lock.raise")}
        request={request}
        done={done}
        close={close}
      >
        {text("lock.raise.text", { days: allDays(wanted) })}
      </Confirm>
    );
  }
  const when = date(serverNow() + (present ?? 0) * DAY_MS);
  return (
    <Confirm
      title={
        wanted === null
          ? text("lock.off.title")
          : text("lock.lower.title", { days: allDays(wanted) })
      }
      action={text("lock.ask")}
      harmless
      request={request}
      done={done}
      close={close}
    >
      {text("lock.lower.text", { days: allDays(present ?? 0), when })}
    </Confirm>
  );
}
