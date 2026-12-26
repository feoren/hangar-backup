import { useCallback, useState, type ReactNode } from "react";

import type { Device, Job } from "./api";
import { AddDevice } from "./AddDevice";
import { Icon } from "./Icon";
import { FirstJob } from "./JobForm";
import { newestRestorable, Progress, StartButton } from "./JobRow";
import { tabOf } from "./live";
import { useEverything, type Everything } from "./Overview";
import { Link, settingsAddress, snapshotAddress } from "./router";
import { shownState, StateMark } from "./RunParts";
import { RecoveryKey } from "./Settings";
import { placeOf, STEPS, type Step } from "./start";
import { text } from "./text";
import { belowOverview } from "./trail";
import { PageTitle, useLostFocus, Waiting } from "./ui";

interface StartPageProps {
  keySaved: boolean;
  /** Asks again who is signed in and whether the key is saved. */
  refresh: () => Promise<void>;
}

/** The way from a new server to the first backup, one step at a time. */
export function StartPage({ keySaved, refresh }: StartPageProps) {
  const { value, error, reload } = useEverything();
  const [keyLater, setKeyLater] = useState(false);
  const [adding, setAdding] = useState(false);
  const close = useCallback(() => {
    setAdding(false);
  }, []);
  const taken = useCallback(() => void reload(), [reload]);
  if (!value) return <Waiting error={error} />;
  const place = placeOf(value, keySaved || keyLater);
  return (
    <div className="first-steps">
      <PageTitle title={text("start")} trail={belowOverview()} tab={tabOf(value.overview.running)}>
        {place.step !== "done" && (
          <Link to="/" className="button quiet">
            {text("start.later")}
          </Link>
        )}
      </PageTitle>
      {error && <Waiting error={error} />}
      {place.step !== "done" && <Steps at={place.step} keySaved={keySaved} />}
      {place.step !== "key" && place.step !== "done" && !keySaved && <KeyUnsaved />}
      {place.step === "key" && (
        <Part title={text("start.key.title")}>
          <RecoveryKey saved={keySaved} refresh={refresh} />
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setKeyLater(true);
            }}
          >
            {text("start.key.later")}
          </button>
        </Part>
      )}
      {place.step === "computer" && (
        <Part title={text("start.computer.title")} card>
          <p>{text("overview.empty")}</p>
          <button
            type="button"
            onClick={() => {
              setAdding(true);
            }}
          >
            <Icon name="plus" />
            {text("device.add")}
          </button>
        </Part>
      )}
      {place.step === "job" && (
        <Part key={place.device.id} title={text("suggest.title")}>
          <FirstJob device={place.device} done={reload} />
        </Part>
      )}
      {place.step === "backup" && (
        <Part title={text("start.backup")} card>
          <FirstBackup device={place.device} job={place.job} all={value} reload={reload} />
        </Part>
      )}
      {place.step === "done" && <Ready all={value} keySaved={keySaved} />}
      {adding && (
        <AddDevice
          known={value.devices}
          take={taken}
          next={text("device.added.next")}
          close={close}
          reload={reload}
        />
      )}
    </div>
  );
}

/** Where somebody is; what was put off is not shown as done. */
function Steps({ at, keySaved }: { at: Step; keySaved: boolean }) {
  const now = STEPS.indexOf(at);
  return (
    <ol className="start-steps" aria-label={text("start.steps")}>
      {STEPS.map((step, index) => {
        const done = index < now && (step !== "key" || keySaved);
        return (
          <li key={step} aria-current={index === now ? "step" : undefined} data-done={done}>
            <span className="step-number" aria-hidden="true">
              {done ? "" : index + 1}
            </span>
            <span className="step-name">
              {text(`start.${step}`)}
              {done && <span className="unseen"> ({text("protect.done")})</span>}
            </span>
          </li>
        );
      })}
    </ol>
  );
}

interface PartProps {
  title: string;
  card?: boolean;
  children: ReactNode;
}

/** One step. What had the focus went with the one before: its heading takes it. */
function Part({ title, card = false, children }: PartProps) {
  const heading = useLostFocus<HTMLHeadingElement>(true);
  return (
    <section className={card ? "card step" : "step"} aria-labelledby="start-step">
      <h2 ref={heading} id="start-step" tabIndex={-1}>
        {title}
      </h2>
      {children}
    </section>
  );
}

interface FirstBackupProps {
  device: Device;
  job: Job;
  all: Everything;
  reload: () => Promise<void>;
}

function FirstBackup({ device, job, all, reload }: FirstBackupProps) {
  const { overview, nowMs } = all;
  const running = overview.running.find((run) => run.jobId === job.id);
  const latest = overview.latest.find((run) => run.jobId === job.id);
  if (running) {
    return (
      <>
        <p>{text("start.running", { device: device.name })}</p>
        <Progress
          run={running}
          platform={device.platform}
          pause={device.pause}
          nowMs={nowMs}
          reload={reload}
        />
      </>
    );
  }
  return (
    <>
      {latest?.state === "failed" ? (
        <div className="notice">
          <StateMark state={shownState(latest)} />
          <p>
            {text("start.failed")}{" "}
            <Link to={`/runs/${String(latest.id)}`}>{text("start.failed.why")}</Link>
          </p>
        </div>
      ) : (
        <p>{text("start.ready", { job: job.name, device: device.name })}</p>
      )}
      <StartButton
        job={job}
        device={device}
        waiting={overview.waiting.find((order) => order.jobId === job.id) ?? null}
        busy={overview.running.some((run) => run.deviceId === device.id)}
        hasBackup={false}
        reload={reload}
        label={text("start.backup.now")}
        main
      />
    </>
  );
}

/** The key was put off, which is said until it is saved. */
function KeyUnsaved() {
  return (
    <p className="notice">
      {text("key.unsaved")} <Link to={settingsAddress("safe", "key")}>{text("key.show")}</Link>
    </p>
  );
}

function Ready({ all, keySaved }: { all: Everything; keySaved: boolean }) {
  const { latest } = all.overview;
  const backup = newestRestorable(latest.filter(({ image }) => image !== true));
  return (
    <Part title={text("start.done")} card>
      <p className="ok-line">{text("start.done.text")}</p>
      <p>{text("start.done.next")}</p>
      {!keySaved && <KeyUnsaved />}
      <div className="actions">
        {backup !== null && (
          <Link to={snapshotAddress(backup, null)} className="button quiet">
            <Icon name="folder" />
            {text("backup.open")}
          </Link>
        )}
        <Link to="/" className="button">
          {text("nav.overview")}
        </Link>
      </div>
    </Part>
  );
}
