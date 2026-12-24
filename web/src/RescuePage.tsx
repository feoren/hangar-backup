import { useCallback, useState, type ReactNode, type SubmitEvent } from "react";

import {
  fetchDevices,
  fetchJobs,
  fetchRuns,
  fetchSession,
  type Answer,
  type Device,
  type Job,
} from "./api";
import { isLocalHost } from "./address";
import {
  createRescueCode,
  endRescue,
  knowsDisks,
  RESCUE_FILE,
  rescueGuide,
  rescueRelease,
  type RescueCode,
} from "./disks";
import { FileIcon } from "./FileIcon";
import { dateTime, release } from "./format";
import { Icon } from "./Icon";
import { Link, newJobAddress } from "./router";
import { useCode } from "./SecondFactor";
import { text } from "./text";
import { Confirm, Dialog, Done, ErrorText, Field, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

interface Situation {
  device: Device;
  /** Its jobs of whole disks. */
  jobs: Job[];
  /** Whether one of them has a backup to write back. */
  hasBackup: boolean;
  version: string;
}

async function fetchSituation(id: number): Promise<Answer<Situation>> {
  const [devices, jobs, session] = await Promise.all([fetchDevices(), fetchJobs(), fetchSession()]);
  if (!devices.ok) return devices;
  if (!jobs.ok) return jobs;
  if (!session.ok) return session;
  const device = devices.value.find((known) => known.id === id);
  if (!device || !knowsDisks(device)) return { ok: false, error: "not_found" };
  const own = jobs.value.filter((job) => job.deviceId === id && job.image?.disk);
  const runs = await Promise.all(own.map((job) => fetchRuns({ job: job.id, before: null })));
  return {
    ok: true,
    value: {
      device,
      jobs: own,
      // Where that cannot be asked, nobody is sent away in an emergency.
      hasBackup: runs.some((answer) => !answer.ok || answer.value.some((run) => run.restorable)),
      version: release(session.value.serverVersion ?? ""),
    },
  };
}

/** The boot stick, step by step, for whoever stands before a computer that no longer starts. */
export function RescuePage({ id }: { id: number }) {
  const load = useCallback(() => fetchSituation(id), [id]);
  const { value, error, reload } = useLoaded(load, null);
  if (!value) return <Waiting error={error} retry={reload} />;
  const { device, jobs, hasBackup, version } = value;
  return (
    <>
      <PageTitle title={text("rescue")} />
      <p className="subtitle">
        <Icon name="computer" />
        <Link to={`/devices/${String(id)}`}>{device.name}</Link>
      </p>
      {jobs.length === 0 ? (
        <section className="card image-backup">
          <p>{text("rescue.no_job")}</p>
          {!device.detached && (
            <Link to={newJobAddress(id, [])} className="button">
              <Icon name="plus" />
              {text("job.new")}
            </Link>
          )}
        </section>
      ) : (
        <>
          <p className="muted">{text("rescue.intro")}</p>
          {!hasBackup && <p className="notice">{text("rescue.no_backup")}</p>}
          <Step number={1} title={text("rescue.load")}>
            <p>{text("rescue.load.text", { file: RESCUE_FILE })}</p>
            <a
              className="button"
              href={rescueRelease(version)}
              target="_blank"
              rel="noopener noreferrer"
            >
              <FileIcon name="download" />
              {text("rescue.load.open", { version })}
            </a>
          </Step>
          <Step number={2} title={text("rescue.make")}>
            <p>{text("rescue.make.text")}</p>
            <ul className="disk-notes">
              <li>{text("rescue.make.etcher", { program: "balenaEtcher" })}</li>
              <li>{text("rescue.make.rufus", { program: "Rufus", mode: "DD" })}</li>
            </ul>
            <p className="notice">{text("rescue.make.lost")}</p>
          </Step>
          <Step number={3} title={text("rescue.boot")}>
            <ol className="disk-notes">
              <li>{text("rescue.boot.cable")}</li>
              <li>{text("rescue.boot.menu", { keys: "F12, F11, F10, F9, F8, Esc" })}</li>
              <li>{text("rescue.boot.secure")}</li>
            </ol>
          </Step>
          <Step number={4} title={text("rescue.type")}>
            <Typing device={device} ready={hasBackup} />
          </Step>
          <p>
            <a href={rescueGuide(version)} target="_blank" rel="noopener noreferrer">
              {text("rescue.guide")}
            </a>
          </p>
        </>
      )}
    </>
  );
}

function Step({ number, title, children }: { number: number; title: string; children: ReactNode }) {
  const id = `step-${String(number)}`;
  return (
    <section className="card step" aria-labelledby={id}>
      <h2 id={id}>
        <span className="step-number" aria-hidden="true">
          {number}
        </span>
        {title}
      </h2>
      {children}
    </section>
  );
}

/** What is typed on the stick: the address of this server and a code, and how to end that again. */
function Typing({ device, ready }: { device: Device; ready: boolean }) {
  const [code, setCode] = useState<RescueCode | null>(null);
  const [open, setOpen] = useState<"code" | "end" | null>(null);
  const [ended, setEnded] = useState(false);
  const close = () => {
    setOpen(null);
  };
  return (
    <>
      <p>{text("rescue.type.text")}</p>
      <dl className="rescue-typed">
        <div>
          <dt>{text("rescue.address")}</dt>
          <dd>
            <code>{location.origin}</code>
          </dd>
        </div>
        {code && (
          <div>
            <dt>{text("rescue.code")}</dt>
            <dd>
              <Code code={code.code} />
            </dd>
          </div>
        )}
      </dl>
      {isLocalHost(location.hostname) && <p className="notice">{text("rescue.local")}</p>}
      {code && (
        <div className="rescue-until">
          <Done key={code.code} focused>
            {text("rescue.code.expires", { when: dateTime(code.expiresMs) })}
          </Done>
          <p className="muted">{text("rescue.code.letters")}</p>
        </div>
      )}
      {ended && <Done focused>{text("rescue.ended")}</Done>}
      <div className="actions at-start">
        <button
          type="button"
          className={code ? "quiet" : undefined}
          disabled={!ready}
          onClick={() => {
            setOpen("code");
          }}
        >
          <Icon name="key" />
          {text(code ? "rescue.code.again" : "rescue.code.make")}
        </button>
        <button
          type="button"
          className="quiet"
          onClick={() => {
            setOpen("end");
          }}
        >
          {text("rescue.end")}
        </button>
      </div>
      <p className="muted">{text("rescue.end.why")}</p>
      {open === "code" && (
        <MakeCode
          device={device}
          close={close}
          done={(made) => {
            setCode(made);
            setEnded(false);
            close();
          }}
        />
      )}
      {open === "end" && (
        <Confirm
          title={text("rescue.end.title")}
          action={text("rescue.end")}
          request={() => endRescue(device.id)}
          done={() => {
            setCode(null);
            setEnded(true);
            close();
          }}
          close={close}
        >
          {text("rescue.end.text")}
        </Confirm>
      )}
    </>
  );
}

/** In its groups of four, so nobody loses the place while typing it on another computer. */
function Code({ code }: { code: string }) {
  return (
    <code className="rescue-code">
      {code.split("-").map((group, index, groups) => (
        <span key={index}>
          {group}
          {index < groups.length - 1 && <i>-</i>}
        </span>
      ))}
    </code>
  );
}

interface MakeCodeProps {
  device: Device;
  close: () => void;
  done: (code: RescueCode) => void;
}

/** With the password: the code opens every backup of a disk of this computer. */
function MakeCode({ device, close, done }: MakeCodeProps) {
  const [password, setPassword] = useState("");
  const { sending, error, send } = useSending();
  const factor = useCode(error);
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => createRescueCode(device.id, password, factor.code));
    if (!factor.asks(answer) && answer?.ok) done(answer.value);
  };
  return (
    <Dialog title={text("rescue.code.make")} close={close}>
      <form onSubmit={(event) => void submit(event)}>
        <p>{text("rescue.code.text", { device: device.name })}</p>
        <Field
          label={text("password.label")}
          type="password"
          autoComplete="current-password"
          value={password}
          change={setPassword}
          required
          autoFocus
        />
        {factor.field}
        <div role="alert">
          {factor.error === "no_backup" ? (
            <p className="error">{text("rescue.no_backup")}</p>
          ) : (
            <ErrorText error={factor.error} />
          )}
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" disabled={sending || password === ""}>
            {text("rescue.code.make")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
