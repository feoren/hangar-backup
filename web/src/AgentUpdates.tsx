// A newer agent for one computer or for several at once. Says nothing where there is none.

import { useRef, useState, type SubmitEvent } from "react";

import { updateAgent, type Device, type ErrorCode } from "./api";
import { Icon } from "./Icon";
import { Why } from "./reason";
import { text } from "./text";
import { Dialog, ErrorText, Toggle } from "./ui";

interface Updatable extends Device {
  update: NonNullable<Device["update"]>;
}

const isUpdatable = (device: Device): device is Updatable => device.update !== null;
const isOrdered = ({ update }: Updatable) => update.order?.state === "waiting";

interface AgentUpdatesProps {
  /** The one of its own page, or all of them. */
  devices: Device[];
  reload: () => Promise<void>;
}

export function AgentUpdates({ devices, reload }: AgentUpdatesProps) {
  const [asking, setAsking] = useState(false);
  const part = useRef<HTMLElement>(null);
  const known = devices.filter(isUpdatable);
  const ordered = known.filter(isOrdered);
  const ready = known.filter((device) => !isOrdered(device));
  const [first] = ready;
  if (known.length === 0) return null;
  const alone = devices.length === 1;
  const failed = alone && first?.update.order?.state === "failed" ? first.update.order : null;
  return (
    <section
      ref={part}
      className="notice banner still updates"
      aria-label={text("update.title")}
      tabIndex={-1}
    >
      <Icon name="update" />
      <div className="held-text">
        {first && (
          <p>
            <strong>
              {ready.length === 1
                ? text("update.one", { name: first.name, version: first.update.version })
                : text("update.several", { count: ready.length })}
            </strong>
          </p>
        )}
        {failed && (
          <p>
            {text("update.failed")}{" "}
            {failed.reason && <Why reason={failed.reason} message={failed.reason.code} />}
          </p>
        )}
        <div role="status">
          {ordered.length > 0 && (
            <p>
              {text("update.ordered", { names: ordered.map(({ name }) => name).join(", ") })}{" "}
              {text(ordered.every(({ online }) => online) ? "update.waits" : "update.offline")}
            </p>
          )}
        </div>
      </div>
      {first && (
        <button
          type="button"
          className="quiet"
          onClick={() => {
            setAsking(true);
          }}
        >
          {text(failed ? "retry" : "update.go")}
        </button>
      )}
      {asking && first && (
        <Order
          devices={ready}
          close={() => {
            setAsking(false);
          }}
          done={() => {
            setAsking(false);
            // The button may be gone with what was ordered.
            part.current?.focus();
          }}
          reload={reload}
        />
      )}
    </section>
  );
}

interface OrderProps {
  devices: Updatable[];
  close: () => void;
  done: () => void;
  reload: () => Promise<void>;
}

/** Orders the update for the chosen ones. Who could not take it stays, with the reason. */
function Order({ devices, close, done, reload }: OrderProps) {
  const [left, setLeft] = useState<ReadonlySet<number>>(new Set());
  const [errors, setErrors] = useState<ReadonlyMap<number, ErrorCode>>(new Map());
  const [sending, setSending] = useState(false);
  const chosen = devices.filter(({ id }) => !left.has(id));
  const [only] = devices.length === 1 ? devices : [];
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    if (sending) return;
    setSending(true);
    const answers = await Promise.all(
      chosen.map(async ({ id }) => ({ id, answer: await updateAgent(id) })),
    );
    // Somebody else was faster: it has the new one by now.
    const refused = answers.flatMap(({ id, answer }) =>
      answer.ok || answer.error === "no_update" ? [] : [[id, answer.error] as const],
    );
    await reload();
    setErrors(new Map(refused));
    setSending(false);
    if (refused.length === 0) done();
  };
  return (
    <Dialog
      title={only ? text("update.ask", { name: only.name }) : text("update.title")}
      close={close}
    >
      <form onSubmit={(event) => void submit(event)}>
        <p>{text("update.text")}</p>
        {only ? (
          <div role="alert">
            <ErrorText error={errors.get(only.id) ?? null} />
          </div>
        ) : (
          <fieldset className="update-list">
            <legend className="unseen">{text("devices")}</legend>
            {devices.map((device) => (
              <div key={device.id}>
                <Toggle
                  label={device.name}
                  hint={`${device.agentVersion} → ${device.update.version}${
                    device.update.order ? `. ${text("update.failed")}` : ""
                  }`}
                  checked={!left.has(device.id)}
                  change={(on) => {
                    const next = new Set(left);
                    if (on) next.delete(device.id);
                    else next.add(device.id);
                    setLeft(next);
                  }}
                />
                <div role="alert" className="indented">
                  <ErrorText error={errors.get(device.id) ?? null} />
                </div>
              </div>
            ))}
          </fieldset>
        )}
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" disabled={sending || chosen.length === 0}>
            {only ? text("update.go") : text("update.go.several", { count: chosen.length })}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
