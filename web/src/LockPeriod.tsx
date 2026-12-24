import { useState, type SubmitEvent } from "react";

import { serverNow } from "./calendar";
import { date } from "./format";
import { Icon } from "./Icon";
import {
  fetchLock,
  lowerLock,
  MAX_LOCK_DAYS,
  raiseLock,
  withdrawLowering,
  type LockStatus,
} from "./people";
import { AgainError, useCode, usePasswordAgain } from "./SecondFactor";
import { text } from "./text";
import { Confirm, Dialog, ErrorText, Field, useSending, Waiting } from "./ui";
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
          reload={reload}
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
  reload: () => Promise<void>;
  close: () => void;
  done: () => void;
}

function Question({ present, wanted, reload, close, done }: QuestionProps) {
  if (wanted !== null && (present === null || wanted > present)) {
    return <Raise first={present === null} days={wanted} close={close} done={done} />;
  }
  const when = date(serverNow() + (present ?? 0) * DAY_MS);
  const lower = async () => {
    const answer = await lowerLock(wanted);
    // By now it would be a longer period: known again, this asks for the password.
    if (!answer.ok && answer.error === "wrong_password") await reload();
    return answer;
  };
  return (
    <Confirm
      title={
        wanted === null
          ? text("lock.off.title")
          : text("lock.lower.title", { days: allDays(wanted) })
      }
      action={text("lock.ask")}
      harmless
      request={lower}
      done={done}
      close={close}
    >
      {text("lock.lower.text", { days: allDays(present ?? 0), when })}
    </Confirm>
  );
}

interface RaiseProps {
  /** None was in force until now. */
  first: boolean;
  days: number;
  close: () => void;
  done: () => void;
}

/** With the password: a longer period cannot be taken back. */
function Raise({ first, days, close, done }: RaiseProps) {
  const again = usePasswordAgain();
  const { sending, error, send } = useSending();
  const factor = useCode(error);
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => raiseLock(days, again.password, factor.code));
    if (factor.asks(answer) || again.refused(answer)) return;
    if (answer?.ok) done();
  };
  return (
    <Dialog
      title={text(first ? "lock.start.title" : "lock.raise.title", { days: allDays(days) })}
      close={close}
    >
      <form onSubmit={(event) => void submit(event)}>
        <p>{text("lock.raise.text", { days: allDays(days) })}</p>
        <Field label={text("password.label")} {...again.input} autoFocus />
        {factor.field}
        <div role="alert">
          <AgainError error={factor.error} />
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" className="danger" disabled={sending || again.password === ""}>
            {text(first ? "lock.start" : "lock.raise")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
