import { useState, type SubmitEvent } from "react";

import { removeDevice, renameDevice, type Device } from "./api";
import { date } from "./format";
import { fetchEverything, JobList, Presence, REFRESH_MS } from "./Overview";
import { Link, navigate } from "./router";
import { text } from "./text";
import { Confirm, Dialog, ErrorText, Field, PageTitle, useSending, Waiting } from "./ui";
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
  return (
    <>
      <PageTitle title={device.name}>
        <button
          type="button"
          className="quiet"
          onClick={() => {
            setOpen("rename");
          }}
        >
          {text("rename")}
        </button>
        <button
          type="button"
          className="quiet"
          onClick={() => {
            setOpen("remove");
          }}
        >
          {text("remove")}
        </button>
      </PageTitle>
      {error && <Waiting error={error} />}
      <p>
        <Presence device={device} nowMs={value.nowMs} />
      </p>
      <dl className="facts card">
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
      <section className="device card">
        <header>
          <h2>{text("jobs")}</h2>
          {value.jobs.some((job) => job.deviceId === id) && (
            <Link to={`/devices/${String(id)}/new-job`} className="button">
              {text("job.new")}
            </Link>
          )}
        </header>
        <JobList device={device} all={value} reload={reload} />
      </section>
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
