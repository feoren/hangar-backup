import { useState, type SubmitEvent } from "react";

import { removeDevice, renameDevice, type Device } from "./api";
import { AgentUpdates } from "./AgentUpdates";
import { Alarms } from "./Alarms";
import { SearchForm } from "./DeviceSearchPage";
import { DeviceLimitsForm } from "./DeviceLimits";
import { date } from "./format";
import { Icon } from "./Icon";
import { fetchEverything, JobList, Presence, REFRESH_MS } from "./Overview";
import { Paused, PauseMenu } from "./Pause";
import { QuotaCard } from "./Quota";
import { Link, navigate } from "./router";
import { text } from "./text";
import { Confirm, Dialog, ErrorText, Field, PageTitle, useSending, Waiting } from "./ui";
import { Unprotected } from "./Unprotected";
import { useLoaded } from "./useLoaded";

export function DevicePage({ id }: { id: number }) {
  const { value, error, reload } = useLoaded(fetchEverything, REFRESH_MS);
  const [open, setOpen] = useState<"rename" | "remove" | null>(null);
  if (!value) return <Waiting error={error} />;
  const device = value.devices.find((known) => known.id === id);
  if (!device) return <Waiting error="not_found" />;
  const close = () => {
    setOpen(null);
  };
  const jobs = value.jobs.filter((job) => job.deviceId === id);
  const hasJobs = jobs.length > 0;
  return (
    <>
      <PageTitle title={device.name}>
        {hasJobs && (
          <>
            <PauseMenu device={device} nowMs={value.nowMs} reload={reload} />
            <Link to={`/devices/${String(id)}/new-job`} className="button">
              <Icon name="plus" />
              {text("job.new")}
            </Link>
          </>
        )}
      </PageTitle>
      <p className="subtitle">
        <Presence device={device} nowMs={value.nowMs} />
      </p>
      {error && <Waiting error={error} />}
      <Paused device={device} nowMs={value.nowMs} reload={reload} />
      <Alarms all={value} reload={reload} jobs={jobs} />
      <AgentUpdates devices={[device]} reload={reload} />
      <section className="device card" aria-labelledby="jobs">
        <header>
          <h2 id="jobs">{text("jobs")}</h2>
        </header>
        <JobList device={device} all={value} reload={reload} />
      </section>
      {/* Before the first job nothing is backed up, and the way to one is right above. */}
      {hasJobs && <Unprotected device={device} jobs={jobs} />}
      {hasJobs && (
        <section className="card" aria-labelledby="search">
          <h2 id="search">{text("search")}</h2>
          <SearchForm device={id} query="" />
        </section>
      )}
      <QuotaCard device={device} jobs={jobs} reload={reload} />
      <section className="card about" aria-labelledby="about">
        <h2 id="about">{text("device.about")}</h2>
        <dl className="facts">
          <div>
            <dt>{text("device.system")}</dt>
            <dd>{device.osVersion}</dd>
          </div>
          <div>
            <dt>{text("device.agent")}</dt>
            <dd>{device.agentVersion}</dd>
          </div>
          <div>
            <dt>{text("device.since")}</dt>
            <dd>{date(device.enrolledAt * 1000)}</dd>
          </div>
        </dl>
        <div className="actions at-start">
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setOpen("rename");
            }}
          >
            {text("rename")}
          </button>
          {hasJobs && (
            <Link to={`/devices/${String(id)}/move`} className="button quiet">
              {text("move")}
            </Link>
          )}
          <button
            type="button"
            className="quiet danger-text"
            onClick={() => {
              setOpen("remove");
            }}
          >
            {text("device.remove.short")}
          </button>
        </div>
      </section>
      {(device.canLimit || device.canWake) && <DeviceLimitsForm device={device} reload={reload} />}
      {open === "rename" && (
        <Rename
          device={device}
          close={close}
          done={() => {
            close();
            void reload();
          }}
        />
      )}
      {open === "remove" && (
        <Confirm
          title={text("device.remove", { name: device.name })}
          action={text("remove")}
          request={() => removeDevice(id)}
          done={() => {
            navigate("/", "replace");
          }}
          close={close}
        >
          {text("device.remove.lost")}
        </Confirm>
      )}
    </>
  );
}

interface RenameProps {
  device: Device;
  close: () => void;
  done: () => void;
}

function Rename({ device, close, done }: RenameProps) {
  const [name, setName] = useState(device.name);
  const { sending, error, send } = useSending();
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => renameDevice(device.id, name));
    if (answer?.ok) done();
  };
  return (
    <Dialog title={text("rename")} close={close}>
      <form onSubmit={(event) => void submit(event)}>
        <Field label={text("name")} value={name} change={setName} maxLength={100} required />
        <div role="alert">
          <ErrorText error={error} />
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" disabled={sending || name.trim() === ""}>
            {text("save")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
