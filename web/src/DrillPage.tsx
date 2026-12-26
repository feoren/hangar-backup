// The emergency drill, step by step: what somebody will need on the day a computer or the server is
// lost gets looked at on a day when nothing is.

import { useEffect, useRef, useState, type ReactNode, type SubmitEvent } from "react";

import { fetchDevices, type Answer, type Device, type ErrorCode } from "./api";
import { serverNow } from "./calendar";
import { knowsDisks } from "./disks";
import {
  DRILL_STEPS,
  fetchDrill,
  finishStep,
  isDrilled,
  tryRecoveryKey,
  type Drill,
  type DrillStep,
} from "./drill";
import { count, date } from "./format";
import { Icon } from "./Icon";
import { Link } from "./router";
import { StateIcon } from "./RunParts";
import { cardAddress } from "./settingsCards";
import { text } from "./text";
import { belowSettings } from "./trail";
import { ErrorText, Field, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

interface Loaded {
  drill: Drill;
  /** Those a boot stick can be for. */
  devices: Device[];
}

async function fetchPage(): Promise<Answer<Loaded>> {
  const [drill, devices] = await Promise.all([fetchDrill(), fetchDevices()]);
  if (!drill.ok) return drill;
  if (!devices.ok) return devices;
  const some = devices.value.filter((device) => !device.detached && knowsDisks(device));
  return { ok: true, value: { drill: drill.value, devices: some } };
}

export function DrillPage() {
  const { value, error, reload } = useLoaded(fetchPage, null);
  if (!value) return <Waiting error={error} retry={reload} />;
  return <Drilling start={value.drill} devices={value.devices} />;
}

function Drilling({ start, devices }: { start: Drill; devices: Device[] }) {
  const [drill, setDrill] = useState(start);
  /** Finished just now, in this window. */
  const [finished, setFinished] = useState(false);
  const [begun, setBegun] = useState(false);
  const resting = drill.done.length === 0 && !begun && isDrilled(drill, serverNow());
  return (
    <>
      <PageTitle title={text("drill")} trail={belowSettings("safe")} />
      <p className="muted">{text("drill.intro")}</p>
      {finished || resting ? (
        <Rest
          drill={drill}
          finished={finished}
          again={() => {
            setFinished(false);
            setBegun(true);
          }}
        />
      ) : (
        <Steps
          drill={drill}
          devices={devices}
          answered={(next) => {
            // The server starts to count anew with the last step.
            setFinished(next.lastAt !== null && next.lastAt !== drill.lastAt);
            setBegun(true);
            setDrill(next);
          }}
        />
      )}
    </>
  );
}

interface RestProps {
  drill: Drill;
  finished: boolean;
  again: () => void;
}

/** Nothing to do until the next one is due. */
function Rest({ drill: { lastAt, dueAt }, finished, again }: RestProps) {
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (finished) heading.current?.focus();
  }, [finished]);
  return (
    <section className="card drill-rest" aria-labelledby="drill-rest">
      <Icon name="check" />
      <div>
        <h2 id="drill-rest" ref={heading} tabIndex={-1}>
          {text(finished ? "drill.finished" : "drill.good")}
        </h2>
        <p>
          {lastAt !== null && text("drill.last", { when: date(lastAt * 1000) })}{" "}
          {dueAt === null
            ? text("drill.next.never")
            : text("drill.next", { when: date(dueAt * 1000) })}
        </p>
        <div className="actions at-start">
          <button type="button" className="quiet" onClick={again}>
            {text("drill.again")}
          </button>
          <Link to={cardAddress("drill")} className="button quiet">
            {text("drill.reminder")}
          </Link>
        </div>
      </div>
    </section>
  );
}

interface StepsProps {
  drill: Drill;
  devices: Device[];
  answered: (drill: Drill) => void;
}

function Steps({ drill, devices, answered }: StepsProps) {
  const open = DRILL_STEPS.filter((step) => !drill.done.includes(step));
  /** Whoever wants to go in another order may. */
  const [chosen, setChosen] = useState<DrillStep | null>(null);
  const shown = chosen !== null && open.includes(chosen) ? chosen : open[0];
  const [before, setBefore] = useState(drill.done.length);
  const [moved, setMoved] = useState(false);
  if (before !== drill.done.length) {
    setBefore(drill.done.length);
    setChosen(null);
    setMoved(true);
  }
  return (
    <>
      <div className="drill-progress">
        <progress
          max={DRILL_STEPS.length}
          value={drill.done.length}
          aria-label={text("drill.progress")}
        />
        <p role="status">
          {text("protect.count", {
            done: count(drill.done.length),
            all: count(DRILL_STEPS.length),
          })}
        </p>
      </div>
      <ol className="drill-steps">
        {DRILL_STEPS.map((step, index) => (
          <li key={step}>
            <StepCard
              step={step}
              number={index + 1}
              done={drill.done.includes(step)}
              skipped={drill.skipped.includes(step)}
              open={step === shown}
              // What had the focus went with the step that is done.
              arrived={moved && step === shown}
              choose={() => {
                setMoved(false);
                setChosen(step);
              }}
            >
              {step === "key" ? (
                <KeyStep answered={answered} />
              ) : (
                <LookedAt step={step} devices={devices} answered={answered} />
              )}
            </StepCard>
          </li>
        ))}
      </ol>
    </>
  );
}

interface StepCardProps {
  step: DrillStep;
  number: number;
  done: boolean;
  /** Done only in so far as there is none. */
  skipped: boolean;
  open: boolean;
  arrived: boolean;
  choose: () => void;
  children: ReactNode;
}

function StepCard({ step, number, done, skipped, open, arrived, choose, children }: StepCardProps) {
  const head = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (arrived) head.current?.focus();
  }, [arrived]);
  const id = `drill-${step}`;
  const title = text(`drill.${step}`);
  return (
    <section
      className="card step drill-step"
      aria-labelledby={id}
      data-done={(done && !skipped) || undefined}
    >
      <h2 id={id}>
        <span className="step-number" aria-hidden="true">
          {done && !skipped ? <StateIcon state="succeeded" /> : count(number)}
        </span>
        {done ? (
          <>
            {title}
            <small>{text(skipped ? "drill.skipped" : "protect.done")}</small>
          </>
        ) : (
          <button ref={head} type="button" className="plain" aria-expanded={open} onClick={choose}>
            {title}
          </button>
        )}
      </h2>
      {open && (
        <div className="drill-body">
          <p>{text(`drill.${step}.do`)}</p>
          <p className="muted">
            <strong>{text("drill.why")}</strong> {text(`drill.${step}.why`)}
          </p>
          {children}
        </div>
      )}
    </section>
  );
}

/** The key is typed from where it lies, goes to the server once and is forgotten here. */
function KeyStep({ answered }: Pick<StepsProps, "answered">) {
  const [key, setKey] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const { sending, error, retryAfter, send } = useSending();
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => tryRecoveryKey(key.trim()));
    if (answer?.ok) {
      setKey("");
      answered(answer.value);
    } else input.current?.focus();
  };
  return (
    <form onSubmit={(event) => void submit(event)}>
      <Field
        ref={input}
        label={text("key")}
        hint={text("drill.key.hint")}
        value={key}
        change={setKey}
        autoComplete="off"
        autoCapitalize="characters"
        autoCorrect="off"
        spellCheck={false}
        maxLength={100}
        required
      />
      <div role="alert">
        <ErrorText error={error} retryAfter={retryAfter} />
        {error === "wrong_key" && (
          <p>
            {text("drill.key.wrong")} <Link to={cardAddress("key")}>{text("key.show")}</Link>
          </p>
        )}
      </div>
      <div className="actions at-start">
        <button type="submit" disabled={sending || key.trim() === ""}>
          {text("drill.key.submit")}
        </button>
      </div>
    </form>
  );
}

interface LookedAtProps extends Omit<StepsProps, "drill"> {
  step: Exclude<DrillStep, "key">;
}

/** Everything but the key: the way there, then one button that says it is so. */
function LookedAt({ step, devices, answered }: LookedAtProps) {
  const { sending, error, retryAfter, send } = useSending();
  const finish = async (skipped: boolean) => {
    const answer = await send(() => finishStep(step, skipped));
    if (answer?.ok) answered(answer.value);
  };
  return (
    <>
      <Ways step={step} devices={devices} />
      <div role="alert">
        <StepError step={step} error={error} retryAfter={retryAfter} />
      </div>
      <div className="actions at-start">
        <button type="button" disabled={sending} onClick={() => void finish(false)}>
          {text(`drill.${step}.done`)}
        </button>
        {step !== "sheet" && (
          <button
            type="button"
            className="quiet"
            disabled={sending}
            onClick={() => void finish(true)}
          >
            {text(`drill.${step}.skip`)}
          </button>
        )}
      </div>
    </>
  );
}

interface StepErrorProps {
  step: LookedAtProps["step"];
  error: ErrorCode | null;
  retryAfter: number | null;
}

function StepError({ step, error, retryAfter }: StepErrorProps) {
  // The server looked for itself and did not find it done.
  if (error === "drill" && (step === "copy" || step === "restore")) {
    return <p className="error">{text(`drill.${step}.missing`)}</p>;
  }
  return <ErrorText error={error} retryAfter={retryAfter} />;
}

/** Where the thing is that this step is about. */
function Ways({ step, devices }: Pick<LookedAtProps, "step" | "devices">) {
  const ways: { to: string; label: string }[] = {
    copy: [{ to: cardAddress("copy"), label: text("drill.copy.open") }],
    restore: [
      { to: "/search", label: text("drill.restore.open") },
      { to: cardAddress("trials"), label: text("trials") },
    ],
    stick: devices.map(({ id, name }) => ({
      to: `/devices/${String(id)}/rescue`,
      label: text("drill.stick.open", { name }),
    })),
    sheet: [{ to: "/emergency", label: text("emergency.open") }],
  }[step];
  if (ways.length === 0) return null;
  return (
    <ul className="drill-ways">
      {ways.map(({ to, label }) => (
        <li key={to}>
          <Link to={to}>{label}</Link>
        </li>
      ))}
    </ul>
  );
}
