// How much the backups of one computer may take on the server, how much they do, and the ways out
// when it is full.

import { useState, type SubmitEvent } from "react";

import { setQuota, type Device, type Job, type Quota } from "./api";
import { bytes, share } from "./format";
import { deviceSettingsAddress, Link } from "./router";
import { text } from "./text";
import { Dialog, Done, ErrorText, useSending } from "./ui";

const UNITS = { GB: 1e9, TB: 1e12 } as const;
type Unit = keyof typeof UNITS;
/** The server takes nothing below 1 GiB; a round number is easier to read. */
const LEAST_BYTES = 2e9;
const NEAR = 0.8;

export type QuotaLevel = "none" | "fine" | "near" | "full";

export function quotaLevel(quota: Quota | null): QuotaLevel {
  if (quota?.bytes == null) return "none";
  const used = quota.usedBytes / quota.bytes;
  return used >= 1 ? "full" : used >= NEAR ? "near" : "fine";
}

interface QuotaCardProps {
  device: Device;
  jobs: Job[];
  reload: () => Promise<void>;
}

export function QuotaCard({ device, jobs, reload }: QuotaCardProps) {
  const [open, setOpen] = useState(false);
  const [saved, setSaved] = useState(false);
  const { quota } = device;
  if (quota === null) return null;
  const { bytes: most, usedBytes: used, measuredMs } = quota;
  const level = quotaLevel(quota);
  const change = (label: string) => (
    <button
      type="button"
      className="quiet"
      onClick={() => {
        setSaved(false);
        setOpen(true);
      }}
    >
      {label}
    </button>
  );
  return (
    <section className="card quota" aria-labelledby="quota">
      <h2 id="quota">{text("quota")}</h2>
      {measuredMs === null ? (
        <p className="muted">{text("storage.measuring")}</p>
      ) : (
        <p>
          <strong>{bytes(used)}</strong>{" "}
          <span className="muted">
            {most === null
              ? text("quota.none")
              : text("quota.of", { size: bytes(most), part: share(used / most) })}
          </span>
        </p>
      )}
      {most !== null && measuredMs !== null && (
        <meter
          min={0}
          max={most}
          value={Math.min(used, most)}
          data-level={level}
          aria-label={text("quota.of", { size: bytes(most), part: share(used / most) })}
        />
      )}
      {(level === "near" || level === "full") && (
        <div className={level === "full" ? "notice quota-out" : "notice still quota-out"}>
          <p role="status">
            <strong>{text(`quota.${level}`)}</strong> {text(`quota.${level}.text`)}
          </p>
          <p>{text("quota.ways")}</p>
          <ul>
            <li>{text("quota.way.raise")}</li>
            {jobs.length > 0 && (
              <>
                <li>
                  {text("quota.way.delete")} <JobLinks jobs={jobs} />
                </li>
                <li>
                  {text("quota.way.rule")} <JobLinks jobs={jobs} edit />
                </li>
              </>
            )}
          </ul>
        </div>
      )}
      <p className="muted">{text("quota.hint")}</p>
      <div className="actions at-start">
        {change(text(most === null ? "quota.set" : "quota.change"))}
        {saved && <Done>{text("saved")}</Done>}
      </div>
      {open && (
        <QuotaDialog
          device={device}
          quota={quota}
          close={() => {
            setOpen(false);
          }}
          done={() => {
            setOpen(false);
            setSaved(true);
            void reload();
          }}
        />
      )}
    </section>
  );
}

/** To the backups of each job, or to its rule. */
function JobLinks({ jobs, edit = false }: { jobs: Job[]; edit?: boolean }) {
  return jobs.map((job, at) => (
    <span key={job.id}>
      {at > 0 && ", "}
      <Link to={`/jobs/${String(job.id)}${edit ? "/edit" : ""}`}>{job.name}</Link>
    </span>
  ));
}

/** For the pages around: says only something when there is little or no room left. */
export function QuotaLine({ device }: { device: Device }) {
  const level = quotaLevel(device.quota);
  if (level !== "near" && level !== "full") return null;
  return (
    <p className={level === "full" ? "notice" : "quota-near"}>
      {text(`quota.${level}`)}{" "}
      <Link to={deviceSettingsAddress(device.id)}>{text("quota.see")}</Link>
    </p>
  );
}

/** A limit that leaves some room for what is still to come. */
function suggested(used: number): number {
  const steps = Math.ceil((used * 1.5) / 50e9);
  return Math.max(1, steps) * 50e9;
}

const unitOf = (size: number): Unit => (size >= UNITS.TB ? "TB" : "GB");
const inUnit = (size: number, unit: Unit) => String(Math.round((size / UNITS[unit]) * 100) / 100);

interface QuotaDialogProps {
  device: Device;
  quota: Quota;
  close: () => void;
  done: () => void;
}

function QuotaDialog({ device, quota, close, done }: QuotaDialogProps) {
  const start = quota.bytes ?? suggested(quota.usedBytes);
  const [unit, setUnit] = useState<Unit>(unitOf(start));
  const [amount, setAmount] = useState(inUnit(start, unitOf(start)));
  const { sending, error, send } = useSending();
  const chosen = Math.round(Number(amount) * UNITS[unit]);
  const save = async (size: number | null) => {
    const answer = await send(() => setQuota(device.id, size));
    if (answer?.ok) done();
  };
  const submit = (event: SubmitEvent) => {
    event.preventDefault();
    void save(chosen);
  };
  return (
    <Dialog title={text("quota.title", { name: device.name })} close={close}>
      <form onSubmit={submit}>
        <div className="field">
          <label htmlFor="quota-amount">{text("quota.most")}</label>
          <div className="amount">
            <input
              id="quota-amount"
              type="number"
              inputMode="decimal"
              min={LEAST_BYTES / UNITS[unit]}
              step="any"
              required
              value={amount}
              onChange={(event) => {
                setAmount(event.target.value);
              }}
            />
            <select
              aria-label={text("quota.unit")}
              value={unit}
              onChange={(event) => {
                setUnit(event.target.value === "TB" ? "TB" : "GB");
              }}
            >
              <option value="GB">GB</option>
              <option value="TB">TB</option>
            </select>
          </div>
          {quota.measuredMs !== null && (
            <small>{text("quota.now", { size: bytes(quota.usedBytes) })}</small>
          )}
        </div>
        <div role="status">
          {chosen > 0 && quota.measuredMs !== null && chosen <= quota.usedBytes && (
            <p className="notice">{text("quota.too_small")}</p>
          )}
        </div>
        <p className="muted">{text("quota.hint")}</p>
        <div role="alert">
          <ErrorText error={error} />
        </div>
        <div className="actions">
          {quota.bytes !== null && (
            <button
              type="button"
              className="quiet"
              disabled={sending}
              onClick={() => void save(null)}
            >
              {text("quota.remove")}
            </button>
          )}
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" disabled={sending}>
            {text("save")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
