import { useState, type SubmitEvent } from "react";

import { setLimits, setWake, type Device, type DeviceLimits } from "./api";
import { text } from "./text";
import { Done, Field, Toggle, useSending } from "./ui";

// The server counts KiB a second, an internet connection is sold in Mbit a second.
const KIB_PER_MBIT = 1_000_000 / 8 / 1024;
const MOST_MBIT = 10_000;

export const toMbit = (kib: number) => Math.round((kib / KIB_PER_MBIT) * 10) / 10;
export const toKib = (mbit: number) => Math.max(64, Math.round(mbit * KIB_PER_MBIT));

/** What scheduled backups of a device wait for, how fast it may send, and whether it wakes up. */
export function DeviceLimitsForm({
  device,
  reload,
}: {
  device: Device;
  reload: () => Promise<void>;
}) {
  const { limits } = device;
  const [slowed, setSlowed] = useState(limits.uploadKibPerSecond !== null);
  const [speed, setSpeed] = useState(
    limits.uploadKibPerSecond === null ? "20" : String(toMbit(limits.uploadKibPerSecond)),
  );
  const [onBattery, setOnBattery] = useState(limits.waitOnBattery);
  const [onMetered, setOnMetered] = useState(limits.waitOnMetered);
  const [wake, setWaking] = useState(device.wake);
  const [saved, setSaved] = useState(false);
  const { sending, error, send } = useSending();
  const change =
    <T,>(set: (value: T) => void) =>
    (value: T) => {
      setSaved(false);
      set(value);
    };
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const next: DeviceLimits = {
      uploadKibPerSecond: slowed ? toKib(Number(speed)) : null,
      waitOnBattery: onBattery,
      waitOnMetered: onMetered,
    };
    const answer = await send(async () => {
      if (device.canWake && wake !== device.wake) {
        const woken = await setWake(device.id, wake);
        if (!woken.ok) return woken;
      }
      return device.canLimit ? setLimits(device.id, next) : { ok: true, value: null };
    });
    if (!answer?.ok) return;
    setSaved(true);
    await reload();
  };
  return (
    <section className="card about" aria-labelledby="limits">
      <h2 id="limits">{text("limits")}</h2>
      <form onSubmit={(event) => void submit(event)}>
        {device.canWake && (
          <Toggle
            label={text("wake")}
            hint={text("wake.hint")}
            checked={wake}
            change={change(setWaking)}
          />
        )}
        {device.canLimit && (
          <>
            <Toggle
              label={text("limits.battery")}
              checked={onBattery}
              change={change(setOnBattery)}
            />
            <Toggle
              label={text("limits.metered")}
              hint={text("limits.metered.hint")}
              checked={onMetered}
              change={change(setOnMetered)}
            />
            <Toggle label={text("limits.speed")} checked={slowed} change={change(setSlowed)} />
          </>
        )}
        {device.canLimit && slowed && (
          <div className="indented short-field">
            <Field
              label={text("limits.speed.unit")}
              type="number"
              inputMode="decimal"
              min={0.6}
              max={MOST_MBIT}
              step="any"
              required
              value={speed}
              change={change(setSpeed)}
            />
          </div>
        )}
        {device.canLimit && <p className="muted">{text("limits.hint")}</p>}
        <div role="alert">
          {error && (
            <p className="error">
              {text(error === "unsupported" ? "limits.unsupported" : `error.${error}`)}
            </p>
          )}
        </div>
        <div className="actions at-start">
          <button type="submit" className="quiet" disabled={sending}>
            {text("save")}
          </button>
          {saved && <Done>{text("saved")}</Done>}
        </div>
      </form>
    </section>
  );
}
