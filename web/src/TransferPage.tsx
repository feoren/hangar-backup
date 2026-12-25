// The same job on other computers: choose them, see which folder is meant on each and whether it is
// there, and make the jobs. Each computer says for itself how it went.

import { useCallback, useRef, useState } from "react";

import {
  createJob,
  fetchDevices,
  fetchJobs,
  type Answer,
  type Device,
  type ErrorCode,
  type Job,
} from "./api";
import { FolderPicker } from "./FolderPicker";
import { Icon } from "./Icon";
import { shownPath } from "./paths";
import { Link, transferAddress } from "./router";
import { fetchSuggestions, lookAgain, type Suggestions } from "./suggestions";
import { text } from "./text";
import {
  counterpart,
  excludesThere,
  hasNamesake,
  lookFor,
  pathsOf,
  settingsThere,
  type Row,
  type Side,
} from "./transfer";
import { Done, ErrorText, PageTitle, Toggle, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

/** In the menu of a job; nothing for the image of a disk, or without another computer. */
export function TransferItem({ job, devices }: { job: Job; devices: Device[] }) {
  if (job.image || targetsOf(job, devices).length === 0) return null;
  return (
    <Link to={transferAddress(job.id)} className="button plain">
      {text("transfer")}
    </Link>
  );
}

const targetsOf = (job: Job, devices: Device[]) =>
  devices.filter((device) => device.id !== job.deviceId && !device.detached);

interface Situation {
  job: Job;
  jobs: Job[];
  source: Device;
  targets: Device[];
  /** What the computer of the job said about its folders. */
  known: Suggestions | null;
}

async function fetchSituation(id: number): Promise<Answer<Situation>> {
  const [jobs, devices] = await Promise.all([fetchJobs(), fetchDevices()]);
  if (!jobs.ok) return jobs;
  if (!devices.ok) return devices;
  const job = jobs.value.find((one) => one.id === id);
  const source = devices.value.find((one) => one.id === job?.deviceId);
  if (!job || !source) return { ok: false, error: "not_found" };
  // Without it the folders at the same place are still found.
  const known = await fetchSuggestions(source.id);
  return {
    ok: true,
    value: {
      job,
      jobs: jobs.value,
      source,
      targets: targetsOf(job, devices.value),
      known: known.ok ? known.value : null,
    },
  };
}

/** How it stands with one computer that was chosen. */
type Plan =
  | { state: "looking" }
  /** It did not answer, so nobody knows whether the folders are there. */
  | { state: "silent" }
  | { state: "ready"; rows: Row[]; to: Side; error: ErrorCode | null }
  | { state: "making"; rows: Row[]; to: Side }
  | { state: "made"; rows: Row[]; to: Side; job: number };

async function planFor(job: Job, from: Side, device: Device): Promise<Plan> {
  const { platform } = device;
  const said = device.canFolders ? await lookAgain(device.id) : null;
  if (said?.ok === false && said.error === "silent") return { state: "silent" };
  const to: Side = { platform, known: said?.ok ? said.value : null };
  const rows: Row[] = [];
  // One after the other: the computer answers one question at a time.
  for (const path of job.paths) {
    const there = counterpart(path, from, to);
    const presence = there === null ? "missing" : await lookFor(device.id, there, platform);
    if (presence === "silent") return { state: "silent" };
    rows.push({ from: path, to: there, there: presence === "there" });
  }
  return { state: "ready", rows, to, error: null };
}

const canMake = (plan: Plan | undefined) =>
  plan?.state === "ready" && pathsOf(plan.rows, plan.to.platform).length > 0;

export function TransferPage({ id }: { id: number }) {
  const load = useCallback(() => fetchSituation(id), [id]);
  const { value, error, reload } = useLoaded(load, null);
  if (!value) return <Waiting error={error} retry={reload} />;
  const { job, source, targets } = value;
  return (
    <>
      <PageTitle title={text("transfer")} />
      <p className="subtitle">
        <Icon name="folder" />
        <Link to={`/jobs/${String(id)}`}>{job.name}</Link>
        <span className="muted">{source.name}</span>
      </p>
      {job.image ? (
        <p className="card empty">{text("transfer.image")}</p>
      ) : targets.length === 0 ? (
        <p className="card empty">{text("transfer.none")}</p>
      ) : (
        <Transfer {...value} />
      )}
    </>
  );
}

function Transfer({ job, jobs, source, targets, known }: Situation) {
  const [plans, setPlans] = useState<ReadonlyMap<number, Plan>>(new Map());
  // An answer for a computer that was let go of or asked again says nothing any more.
  const asked = useRef(new Map<number, number>());
  const from: Side = { platform: source.platform, known };

  const set = (device: Device, plan: Plan | null) => {
    setPlans((before) => {
      const next = new Map(before);
      if (plan) next.set(device.id, plan);
      else next.delete(device.id);
      return next;
    });
  };
  const look = async (device: Device) => {
    const turn = (asked.current.get(device.id) ?? 0) + 1;
    asked.current.set(device.id, turn);
    set(device, { state: "looking" });
    const plan = await planFor(job, from, device);
    if (asked.current.get(device.id) === turn) set(device, plan);
  };
  const letGo = (device: Device) => {
    asked.current.set(device.id, (asked.current.get(device.id) ?? 0) + 1);
    set(device, null);
  };
  const make = async (device: Device, { rows, to }: { rows: Row[]; to: Side }) => {
    set(device, { state: "making", rows, to });
    const answer = await createJob(device.id, settingsThere(job, rows, source.platform, to));
    set(
      device,
      answer.ok
        ? { state: "made", rows, to, job: answer.value.id }
        : { state: "ready", rows, to, error: answer.error },
    );
  };

  const chosen = targets.filter((device) => plans.has(device.id));
  const states = chosen.map((device) => plans.get(device.id));
  const ready = chosen.filter((device) => canMake(plans.get(device.id)));
  const busy = states.some((plan) => plan?.state === "looking" || plan?.state === "making");
  const allMade = states.length > 0 && states.every((plan) => plan?.state === "made");
  return (
    <>
      <section className="card step" aria-labelledby="transfer-what">
        <h2 id="transfer-what">{text("transfer.what")}</h2>
        <p>{text("transfer.text")}</p>
        <p className={job.hooks || job.onConnect ? "notice" : "muted"}>
          {text("transfer.not_taken")}
        </p>
        {job.schedules.length === 0 && <p className="notice">{text("transfer.no_times")}</p>}
      </section>
      <section className="card step" aria-labelledby="transfer-to">
        <h2 id="transfer-to">{text("transfer.to")}</h2>
        <ul className="transfer-targets">
          {targets.map((device) => {
            const plan = plans.get(device.id);
            return (
              <li key={device.id}>
                <Toggle
                  label={device.name}
                  hint={device.online ? device.osVersion : text("transfer.offline")}
                  checked={plan !== undefined}
                  disabled={!device.online || plan?.state === "making" || plan?.state === "made"}
                  change={(on) => {
                    if (on) void look(device);
                    else letGo(device);
                  }}
                />
                {plan && (
                  <Target
                    job={job}
                    source={source}
                    device={device}
                    plan={plan}
                    namesake={hasNamesake(job.name, device, jobs)}
                    look={() => void look(device)}
                    change={(rows) => {
                      if (plan.state === "ready") set(device, { ...plan, rows, error: null });
                    }}
                  />
                )}
              </li>
            );
          })}
        </ul>
      </section>
      <div className="actions form-end">
        {!busy && ready.length === 0 && !allMade && (
          <small className="missing">
            {text(chosen.length === 0 ? "transfer.missing.computer" : "transfer.missing.folder")}
          </small>
        )}
        <Link to={`/jobs/${String(job.id)}`} className="button quiet">
          {text(allMade ? "transfer.back" : "cancel")}
        </Link>
        {!allMade && (
          <button
            type="button"
            disabled={busy || ready.length === 0}
            onClick={() => {
              for (const device of ready) {
                const plan = plans.get(device.id);
                if (plan?.state === "ready") void make(device, plan);
              }
            }}
          >
            {ready.length === 0
              ? text("job.create")
              : text("transfer.submit", { count: ready.length })}
          </button>
        )}
      </div>
    </>
  );
}

interface TargetProps {
  job: Job;
  source: Device;
  device: Device;
  plan: Plan;
  namesake: boolean;
  look: () => void;
  change: (rows: Row[]) => void;
}

/** What becomes of the folders on one computer, and how it went. */
function Target({ job, source, device, plan, namesake, look, change }: TargetProps) {
  const [picking, setPicking] = useState<Row | null>(null);
  const [checking, setChecking] = useState(false);
  if (plan.state === "looking") {
    return (
      <p className="muted" role="status">
        {text("transfer.looking")}
      </p>
    );
  }
  if (plan.state === "silent") {
    return (
      <div className="notice" role="alert">
        <p>{text("transfer.silent", { device: device.name })}</p>
        <button type="button" className="quiet" onClick={look}>
          {text("retry")}
        </button>
      </div>
    );
  }
  const { rows, to } = plan;
  const { lost } = excludesThere(job.excludes, rows, source.platform, to);
  const take = async (row: Row, path: string) => {
    setPicking(null);
    setChecking(true);
    // Somebody may have typed it.
    const presence = await lookFor(device.id, path, device.platform);
    setChecking(false);
    // Then nothing is known of the others either.
    if (presence === "silent") {
      look();
      return;
    }
    const there = presence === "there";
    change(rows.map((one) => (one.from === row.from ? { ...one, to: path, there } : one)));
  };
  return (
    <div className="transfer-plan">
      {namesake && plan.state === "ready" && (
        <p className="notice">{text("transfer.namesake", { name: job.name })}</p>
      )}
      <ul>
        {rows.map((row) => (
          <li key={row.from}>
            <div>
              <small>{shownPath(row.from, source.platform)}</small>
              {row.to !== null && <code>{shownPath(row.to, device.platform)}</code>}
              <Presence row={row} />
            </div>
            {plan.state === "ready" && (
              <button
                type="button"
                className="quiet"
                disabled={checking}
                aria-label={text("transfer.pick", {
                  folder: shownPath(row.from, source.platform),
                })}
                onClick={() => {
                  setPicking(row);
                }}
              >
                {text(row.there ? "restore.folder.change" : "restore.folder.choose")}
              </button>
            )}
          </li>
        ))}
      </ul>
      {plan.state === "ready" && !canMake(plan) && (
        <p className="transfer-missing">{text("transfer.missing.folder")}</p>
      )}
      {lost.length > 0 && (
        <p className="muted">{text("transfer.lost", { patterns: lost.join(", ") })}</p>
      )}
      <div role="alert">{plan.state === "ready" && <ErrorText error={plan.error} />}</div>
      {plan.state === "making" && (
        <p className="muted" role="status">
          {text("transfer.making")}
        </p>
      )}
      {plan.state === "made" && (
        <div className="transfer-made">
          <Done>{text("transfer.made")}</Done>
          <Link to={`/jobs/${String(plan.job)}`}>{text("transfer.open")}</Link>
        </div>
      )}
      {picking && (
        <FolderPicker
          device={device}
          title={text("restore.folder.choose")}
          several={false}
          chosen={[]}
          done={([path]) => {
            if (path !== undefined) void take(picking, path);
          }}
          close={() => {
            setPicking(null);
          }}
        />
      )}
    </div>
  );
}

function Presence({ row }: { row: Row }) {
  if (row.there) return <span className="ok-line">{text("transfer.there")}</span>;
  return (
    <span className="transfer-missing">
      <Icon name="warning" />
      {text(row.to === null ? "transfer.unclear" : "transfer.gone")}
    </span>
  );
}
