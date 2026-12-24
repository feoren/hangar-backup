import { useCallback, useEffect, useRef, useState, type ReactNode, type SubmitEvent } from "react";

import { AddDevice } from "./AddDevice";
import {
  browse,
  fetchCommand,
  fetchDevices,
  fetchJobs,
  fetchRestore,
  fetchStorage,
  type Answer,
  type CommandResult,
  type Device,
  type ErrorCode,
  type Job,
  type Restore,
} from "./api";
import { moveDevice, newRequestId, type MoveRequest } from "./ease";
import { FolderPicker } from "./FolderPicker";
import { bytes, count } from "./format";
import { Icon } from "./Icon";
import { concerns, homeOf, homeThere, isAboveHomes, isSameFolder, meet } from "./move";
import { REFRESH_MS } from "./Overview";
import { parentOf, plain, shownPath, typedPath } from "./paths";
import { Why } from "./reason";
import { Link, movedAddress, navigate } from "./router";
import { StateMark } from "./RunParts";
import { text } from "./text";
import { Choice, ErrorText, Field, PageTitle, Toggle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

/** Their number hardly changes while somebody looks at this page. */
const AMOUNTS_REFRESH_MS = 60_000;

interface Known {
  devices: Device[];
  jobs: Job[];
}

async function fetchKnown(): Promise<Answer<Known>> {
  const [devices, jobs] = await Promise.all([fetchDevices(), fetchJobs()]);
  if (!devices.ok) return devices;
  if (!jobs.ok) return jobs;
  return { ok: true, value: { devices: devices.value, jobs: jobs.value } };
}

/** Takes the jobs of a computer over to a new one, and with them its files. */
export function MovePage({ id }: { id: number }) {
  const { value, error, reload } = useLoaded(fetchKnown, REFRESH_MS);
  if (!value) return <Waiting error={error} retry={reload} />;
  const old = value.devices.find((device) => device.id === id);
  if (!old) return <Waiting error="not_found" />;
  const jobs = value.jobs.filter((job) => job.deviceId === id);
  return (
    <>
      <PageTitle title={text("move")} />
      <p className="subtitle">
        <Icon name="computer" />
        <Link to={`/devices/${String(id)}`}>{old.name}</Link>
      </p>
      {jobs.length === 0 ? (
        <p className="card empty">{text("move.no_jobs")}</p>
      ) : (
        <MoveForm old={old} jobs={jobs} known={value} reload={reload} />
      )}
    </>
  );
}

const isDisk = (job: Job) => Boolean(job.image?.disk);

/** Why a job cannot come along to that computer. */
function obstacle(job: Job, target: Device | undefined) {
  if (!target) return null;
  const hooks = job.hooks && (job.hooks.before !== null || job.hooks.after !== null);
  const missing =
    (job.image && !target.canImage) ||
    (job.image?.disk && !target.canDisks) ||
    (hooks && !target.canHooks) ||
    (job.onConnect && !target.canDrives);
  return missing ? ("limits.unsupported" as const) : null;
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

/** How many backups each job has. The days are of no interest here. */
const fetchAmounts = () => fetchStorage(30, 0);

/** Nobody can say whether the order arrived: the answer got lost, not necessarily the move. */
const isUnsure = (error: ErrorCode | null) =>
  error === "unreachable" || error === "timeout" || error === "other";

interface MoveFormProps {
  old: Device;
  jobs: Job[];
  known: Known;
  reload: () => Promise<void>;
}

function MoveForm({ old, jobs, known, reload }: MoveFormProps) {
  const { platform } = old;
  const { devices } = known;
  const others = devices.filter((device) => device.id !== old.id && !device.detached);
  const fitting = others.filter((device) => device.platform === platform);
  // The one that came last is most likely the new one.
  const [picked, setPicked] = useState<number | null>(null);
  const newest = [...fitting].sort((one, other) => other.enrolledAt - one.enrolledAt)[0];
  const target = fitting.find((device) => device.id === picked) ?? newest;
  // A whole disk stays with the old computer unless somebody says that it moves over as well.
  const [left, setLeft] = useState(() => jobs.filter(isDisk).map(({ id }) => id));
  const chosen = jobs.filter((job) => !left.includes(job.id) && obstacle(job, target) === null);
  const [restore, setRestore] = useState(true);
  const [adding, setAdding] = useState(false);

  const folder = useFolder(homeOf(chosen, platform), target);
  const from = typedPath(folder.from, platform);
  const to = typedPath(folder.to, platform);
  const renamed = folder.way === "other" && !isSameFolder(from, to, platform);

  const { value: amounts } = useLoaded(fetchAmounts, AMOUNTS_REFRESH_MS);
  const { sending, error, send } = useSending();
  const [lost, setLost] = useState<Lost | null>(null);
  /** An order that may have arrived: sent again as it was, it is the same one for the server. */
  const unsure = useRef<MoveRequest | null>(null);
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    if (!target) return;
    setLost(null);
    const order = {
      toDevice: target.id,
      jobs: chosen.map((job) => job.id),
      folder: renamed ? { from, to } : null,
      restore,
    };
    const again = { ...order, requestId: unsure.current?.requestId ?? "" };
    const same = JSON.stringify(again) === JSON.stringify(unsure.current);
    const request = same ? again : { ...order, requestId: newRequestId() };
    const answer = await send(() => moveDevice(old.id, request));
    if (answer) unsure.current = !answer.ok && isUnsure(answer.error) ? request : null;
    if (answer?.ok) {
      navigate(movedAddress(target.id, answer.value.jobs, answer.value.restores), "replace");
    } else if (answer && isUnsure(answer.error)) {
      setLost({ device: target.id, before: known.jobs.map((job) => job.id) });
    }
  };
  const missingFolder = () => {
    if (folder.way === null) {
      return folder.look.state === "looking" ? "move.missing.looking" : "move.missing.choice";
    }
    if (folder.way === "same") return null;
    if (from === "" || to === "" || !concerns(chosen, from, platform)) return "move.missing.folder";
    return renamed && meet(from, to, platform) ? "move.missing.apart" : null;
  };
  const missing =
    target === undefined
      ? "move.missing.target"
      : chosen.length === 0
        ? "move.missing.jobs"
        : missingFolder();

  return (
    <>
      <p className="notice calm">{text("move.safe", { device: old.name })}</p>
      <form className="job-form" onSubmit={(event) => void submit(event)}>
        <Step number={1} title={text("move.target")}>
          {others.length > 0 && (
            <div className="content-choices" role="radiogroup" aria-labelledby="step-1">
              {others.map((device) => (
                <Choice
                  key={device.id}
                  name="target"
                  checked={device.id === target?.id}
                  disabled={device.platform !== platform}
                  choose={() => {
                    setPicked(device.id);
                  }}
                  label={device.name}
                  hint={
                    device.platform === platform
                      ? text(device.online ? "device.online" : "device.offline")
                      : text("move.other_system")
                  }
                />
              ))}
            </div>
          )}
          {target && !target.online && <p className="muted">{text("move.offline")}</p>}
          {fitting.length === 0 && <p className="muted">{text("move.none")}</p>}
          <button
            type="button"
            className={fitting.length === 0 ? undefined : "quiet"}
            onClick={() => {
              setAdding(true);
            }}
          >
            <Icon name="plus" />
            {text("device.add")}
          </button>
        </Step>
        <Step number={2} title={text("move.jobs")}>
          <div className="move-jobs" role="group" aria-labelledby="step-2">
            {jobs.map((job) => {
              const blocked = obstacle(job, target);
              return (
                <Toggle
                  key={job.id}
                  label={job.name}
                  hint={
                    blocked !== null
                      ? text(blocked)
                      : isDisk(job)
                        ? text("disk.move")
                        : job.image
                          ? text("move.image")
                          : job.paths.map((path) => shownPath(path, platform)).join(", ")
                  }
                  checked={chosen.includes(job)}
                  disabled={blocked !== null}
                  change={(taken) => {
                    setLeft(taken ? left.filter((other) => other !== job.id) : [...left, job.id]);
                  }}
                />
              );
            })}
          </div>
        </Step>
        <Step number={3} title={text("move.folder")}>
          {target ? (
            <FolderStep folder={folder} target={target}>
              {isAboveHomes(chosen, platform) && folder.way !== "other" && (
                <p className="muted">{text("move.folder.above")}</p>
              )}
            </FolderStep>
          ) : (
            <p className="muted">{text("move.missing.target")}</p>
          )}
        </Step>
        <Step number={4} title={text("move.files")}>
          <div className="content-choices" role="radiogroup" aria-labelledby="step-4">
            <Choice
              name="restore"
              checked={restore}
              choose={() => {
                setRestore(true);
              }}
              label={text("move.files.yes")}
              hint={text("move.files.yes.hint")}
            />
            <Choice
              name="restore"
              checked={!restore}
              choose={() => {
                setRestore(false);
              }}
              label={text("move.files.no")}
              hint={text("move.files.no.hint")}
            />
          </div>
        </Step>
        <Step number={5} title={text("move.summary")}>
          <ul className="move-summary">
            {target && chosen.length > 0 && (
              <li>
                {text("move.summary.jobs", {
                  jobs: namesOf(chosen),
                  from: old.name,
                  to: target.name,
                })}
              </li>
            )}
            {renamed && missing === null && (
              <li>
                {text(restore ? "move.summary.folder" : "move.summary.rename", {
                  from: shownPath(from, platform),
                  to: shownPath(to, platform),
                })}
              </li>
            )}
            {!restore && <li>{text("move.summary.no_restore")}</li>}
            {amounts && (
              <WhatComes
                jobs={chosen}
                restore={restore}
                backedUp={
                  new Set(amounts.jobs.filter((job) => job.snapshots > 0).map((job) => job.jobId))
                }
              />
            )}
            <li>{text("move.summary.old", { device: old.name })}</li>
          </ul>
        </Step>
        <div role="alert">
          {error === "unsupported" ? (
            <p className="error">{text("move.unsupported")}</p>
          ) : (
            <ErrorText error={isUnsure(error) ? null : error} />
          )}
        </div>
        <LostOrder
          lost={lost}
          actions={(sendable) => (
            <div className="actions form-end">
              {missing !== null && <small className="missing">{text(missing)}</small>}
              <Link to={`/devices/${String(old.id)}`} className="button quiet">
                {text("cancel")}
              </Link>
              <button type="submit" disabled={sending || missing !== null || !sendable}>
                {text("move.submit")}
              </button>
            </div>
          )}
        />
      </form>
      {adding && (
        <AddDevice
          known={devices}
          reload={reload}
          take={(device) => {
            setPicked(device.id);
          }}
          close={() => {
            setAdding(false);
          }}
        />
      )}
    </>
  );
}

const namesOf = (jobs: Job[]) => jobs.map((job) => job.name).join(", ");

interface WhatComesProps {
  jobs: Job[];
  restore: boolean;
  /** The jobs that have a backup. */
  backedUp: ReadonlySet<number>;
}

/** What becomes of each job over there: only what is true for the ones that were chosen. */
function WhatComes({ jobs, restore, backedUp }: WhatComesProps) {
  const waits = (job: Job) => restore && !job.image && backedUp.has(job.id);
  const lines = [
    ["move.summary.files", jobs.filter(waits)],
    ["move.summary.wait", jobs.filter((job) => job.enabled && waits(job))],
    ["move.summary.image", jobs.filter((job) => restore && job.image && !isDisk(job))],
    ["move.summary.empty", jobs.filter((job) => restore && !job.image && !backedUp.has(job.id))],
    [
      "move.summary.now",
      jobs.filter((job) => job.enabled && job.schedules.length > 0 && !waits(job) && !isDisk(job)),
    ],
    // Whatever it was here: the disk it names is one of the old computer.
    ["move.summary.disk", jobs.filter(isDisk)],
    ["move.summary.off", jobs.filter((job) => !job.enabled && !isDisk(job))],
  ] as const;
  return lines.map(
    ([key, which]) => which.length > 0 && <li key={key}>{text(key, { jobs: namesOf(which) })}</li>,
  );
}

/** An order whose answer never came. */
interface Lost {
  /** The computer it was sent to, whatever is chosen in the form since. */
  device: number;
  /** The jobs that were there before it. */
  before: number[];
}

interface LostOrderProps {
  /** `null` as long as every answer came. */
  lost: Lost | null;
  /** The buttons below the form, and whether the order may be sent. */
  actions: (sendable: boolean) => ReactNode;
}

/** After an order without an answer: looks first whether the jobs are there. A second one sent
 * blindly would make each of them twice. */
function LostOrder({ lost, actions }: LostOrderProps) {
  return lost === null ? actions(true) : <Arrival lost={lost} actions={actions} />;
}

interface ArrivalProps extends LostOrderProps {
  lost: Lost;
}

function Arrival({ lost, actions }: ArrivalProps) {
  const { value } = useLoaded(fetchKnown, REFRESH_MS);
  const come = value?.jobs.filter(
    ({ id, deviceId }) => deviceId === lost.device && !lost.before.includes(id),
  );
  if (come && come.length > 0) {
    return (
      <div className="notice calm lost">
        <p role="status">
          <strong>{text("move.lost.there")}</strong> {namesOf(come)}
        </p>
        <Link
          to={movedAddress(
            lost.device,
            come.map(({ id }) => id),
            [],
          )}
          className="button"
        >
          {text("move.go_on")}
        </Link>
      </div>
    );
  }
  return (
    <>
      <div className="notice lost">
        <p role="status">{text(come ? "move.lost.none" : "move.lost")}</p>
        {!come && <progress aria-label={text("move.lost")} />}
      </div>
      {actions(come !== undefined)}
    </>
  );
}

type Way = "same" | "other";

/** What is known of the person's folder on the new computer. */
type Look =
  /** No job lies in the folder of a person. */
  | { state: "none" }
  | { state: "looking" }
  | { state: "found"; path: string }
  /** Several people are there, or nobody yet. */
  | { state: "unclear" }
  /** The computer is offline or does not answer. */
  | { state: "unseen" };

/** Looks what the folder of the person is called over there. Each question is asked once. */
function useLook(home: string | null, target: Device | undefined) {
  const [seen, setSeen] = useState<{ asked: string; look: Look } | null>(null);
  const [turn, setTurn] = useState(0);
  const device = target?.id;
  const platform = target?.platform;
  const asked = `${String(device)} ${String(turn)} ${home ?? ""}`;
  const known = seen?.asked === asked ? seen.look : null;
  const asks = target?.online === true && home !== null && known === null;
  useEffect(() => {
    if (!asks || device === undefined || platform === undefined) return;
    let current = true;
    void browse(device, parentOf(home)).then((answer) => {
      if (!current) return;
      const path = answer.ok ? homeThere(home, answer.value.entries, platform) : null;
      setSeen({
        asked,
        look: !answer.ok
          ? { state: "unseen" }
          : path === null
            ? { state: "unclear" }
            : { state: "found", path },
      });
    });
    return () => {
      current = false;
    };
  }, [asks, asked, device, home, platform]);
  const look: Look =
    home === null ? { state: "none" } : (known ?? { state: asks ? "looking" : "unseen" });
  return {
    look,
    again: () => {
      setTurn((before) => before + 1);
    },
  };
}

interface Folder {
  look: Look;
  again: () => void;
  /** `null` as long as neither the computer nor the person has said it. */
  way: Way | null;
  from: string;
  to: string;
  /** Whether what is chosen is what was found there. */
  found: boolean;
  say: (said: { way: Way; from?: string; to?: string }) => void;
}

/** What the person says stays, whatever is found later. */
function useFolder(home: string | null, target: Device | undefined): Folder {
  const { look, again } = useLook(home, target);
  const [said, setSaid] = useState<{ way?: Way; from?: string; to?: string }>({});
  const shown = (path: string | null) =>
    path === null || target === undefined ? "" : shownPath(path, target.platform);
  const there = look.state === "found" ? look.path : null;
  const proposed: Way | null =
    there !== null ? (there === home ? "same" : "other") : look.state === "none" ? "same" : null;
  const suggestion = there !== null && there !== home ? shown(there) : "";
  const to = said.to ?? suggestion;
  return {
    look,
    again,
    way: said.way ?? proposed,
    from: said.from ?? shown(home),
    to,
    found: suggestion !== "" && to === suggestion,
    say: (next) => {
      setSaid((before) => ({ ...before, ...next }));
    },
  };
}

interface FolderStepProps {
  folder: Folder;
  target: Device;
  children: ReactNode;
}

/** One line where the folder was found, a question where it was not. */
function FolderStep({ folder, target, children }: FolderStepProps) {
  const { look, way, from, to, say } = folder;
  const [open, setOpen] = useState(false);
  const [picking, setPicking] = useState(false);
  const choices = useRef<HTMLDivElement>(null);
  // The button that was pressed is gone then.
  useEffect(() => {
    if (!open) return;
    const all = choices.current;
    (all?.querySelector<HTMLElement>("input:checked") ?? all?.querySelector("input"))?.focus();
  }, [open]);
  const { platform, name: device } = target;
  const byHand = (label: "change" | "move.folder.by_hand") => (
    <button
      type="button"
      className="quiet"
      onClick={() => {
        // From here on it is the person's word, also when something else is found later.
        if (way !== null) say({ way, from, to });
        setOpen(true);
      }}
    >
      {text(label)}
    </button>
  );
  if (!open && look.state === "looking") {
    return (
      <div className="move-found">
        <p role="status">{text("move.folder.looking", { device })}</p>
        <progress aria-label={text("move.folder.looking", { device })} />
        {byHand("move.folder.by_hand")}
      </div>
    );
  }
  if (!open && look.state === "found") {
    return (
      <div className="move-found">
        <p role="status">
          {way === "same"
            ? text("move.folder.fits", { folder: from })
            : text("move.summary.folder", { from, to })}
        </p>
        {byHand("change")}
      </div>
    );
  }
  return (
    <>
      {look.state === "unclear" && <p role="status">{text("move.folder.unclear", { device })}</p>}
      {look.state === "unseen" && (
        <div className="move-found">
          <p role="status">{text("move.folder.unseen", { device })}</p>
          {target.online && (
            <button type="button" className="quiet" onClick={folder.again}>
              {text("retry")}
            </button>
          )}
        </div>
      )}
      {children}
      <div ref={choices} className="content-choices" role="radiogroup" aria-labelledby="step-3">
        <Choice
          name="folder"
          checked={way === "same"}
          choose={() => {
            setOpen(true);
            say({ way: "same" });
          }}
          label={text("move.folder.same")}
          hint={look.state === "none" ? text("move.folder.same.hint") : from}
        />
        <Choice
          name="folder"
          checked={way === "other"}
          choose={() => {
            setOpen(true);
            say({ way: "other" });
          }}
          label={text("move.folder.other")}
          hint={text("move.folder.other.hint")}
        />
      </div>
      {way === "other" && (
        <div className="move-folder">
          <Field
            label={text("move.folder.from")}
            value={from}
            change={(value) => {
              say({ way, from: value });
            }}
            autoComplete="off"
            spellCheck={false}
            required
          />
          <Field
            label={text("move.folder.to")}
            hint={text(folder.found ? "move.folder.found" : "move.folder.to.hint")}
            value={to}
            change={(value) => {
              say({ way, to: value });
            }}
            autoComplete="off"
            spellCheck={false}
            required
          />
          {target.online && (
            <button
              type="button"
              className="quiet"
              onClick={() => {
                setPicking(true);
              }}
            >
              <Icon name="folder" />
              {text("restore.folder.choose")}
            </button>
          )}
        </div>
      )}
      {picking && (
        <FolderPicker
          device={target}
          title={text("restore.folder.choose")}
          several={false}
          chosen={to === "" ? [] : [typedPath(to, platform)]}
          done={([path]) => {
            if (path !== undefined) say({ way: "other", to: shownPath(path, platform) });
            setPicking(false);
          }}
          close={() => {
            setPicking(false);
          }}
        />
      )}
    </>
  );
}

// Afterwards: how it goes on the new computer

interface MovedState {
  device: Device;
  jobs: Job[];
  restores: { id: number; result: CommandResult | null; entry: Restore | null }[];
}

async function fetchMoved(
  id: number,
  jobIds: number[],
  restoreIds: number[],
): Promise<Answer<MovedState>> {
  const [known, ...restores] = await Promise.all([
    fetchKnown(),
    ...restoreIds.map(async (order) => {
      const [status, entry] = await Promise.all([fetchCommand(order), fetchRestore(order)]);
      return { id: order, status, entry };
    }),
  ]);
  if (!known.ok) return known;
  const device = known.value.devices.find((other) => other.id === id);
  if (!device) return { ok: false, error: "not_found" };
  const failed = restores.find(({ status }) => !status.ok && status.error !== "not_found");
  if (failed && !failed.status.ok) return failed.status;
  return {
    ok: true,
    value: {
      device,
      jobs: jobIds.flatMap((job) => known.value.jobs.filter((other) => other.id === job)),
      // The server forgets the answer after a week.
      restores: restores.flatMap(({ id: order, status, entry }) =>
        status.ok
          ? [{ id: order, result: status.value.result, entry: entry.ok ? entry.value : null }]
          : [],
      ),
    },
  };
}

interface MovedPageProps {
  /** The new computer. */
  id: number;
  jobs: number[];
  restores: number[];
}

const idsOf = (joined: string) => (joined === "" ? [] : joined.split(",").map(Number));

export function MovedPage({ id, jobs, restores }: MovedPageProps) {
  // As text: the lists are new ones each time the address is read.
  const [jobIds, restoreIds] = [jobs.join(), restores.join()];
  const load = useCallback(
    () => fetchMoved(id, idsOf(jobIds), idsOf(restoreIds)),
    [id, jobIds, restoreIds],
  );
  const { value, error, reload } = useLoaded(load, REFRESH_MS);
  if (!value) return <Waiting error={error} retry={reload} />;
  const { device } = value;
  // What the server forgot about a restore, a job that is still off remembers.
  const held = (why: Job["held"]) => value.jobs.some((job) => job.held === why);
  const open = held("restoring") || value.restores.some(({ result }) => result === null);
  const trouble =
    held("restore_failed") ||
    value.restores.some(({ result }) => result !== null && !isWell(result));
  return (
    <>
      <PageTitle title={text("moved", { device: device.name })} />
      {error && <Waiting error={error} />}
      <section
        className="card outcome"
        data-state={open ? "running" : trouble ? "warnings" : "succeeded"}
      >
        <div role="status">
          <h2>{text(open ? "moved.running" : trouble ? "moved.trouble" : "moved.done")}</h2>
          {open && (
            <p className="muted">{text(device.online ? "moved.running.hint" : "run.waits")}</p>
          )}
          {!open && trouble && (
            <p>{text(held("restore_failed") ? "moved.next.jobs" : "moved.next.files")}</p>
          )}
          {!open && <p className="muted">{text("moved.old")}</p>}
        </div>
      </section>
      {value.restores.length > 0 && (
        <>
          <h2 className="runs-title">{text("restores")}</h2>
          <div className="lists">
            <ul className="card rows moved">
              {value.restores.map(({ id: order, result, entry }) => (
                <li key={order} className="row">
                  <span className="row-what">
                    <Link to={`/restores/${String(order)}`}>
                      {entry?.jobName ?? text("restore")}
                    </Link>
                    <Far entry={entry} result={result} />
                  </span>
                  <span className="row-state">
                    <RestoreMark result={result} started={entry?.progress != null} />
                  </span>
                </li>
              ))}
            </ul>
          </div>
        </>
      )}
      <h2 className="runs-title">{text("moved.jobs")}</h2>
      <div className="lists">
        <ul className="card rows moved">
          {value.jobs.map((job) => (
            <li key={job.id} className="row">
              <span className="row-what">
                <Link to={`/jobs/${String(job.id)}`}>{job.name}</Link>
                <small>
                  {job.image?.disk
                    ? text("disk.of", { size: bytes(job.image.disk.bytes) })
                    : job.image
                      ? plain(job.image.source)
                      : job.paths.map((path) => shownPath(path, device.platform)).join(", ")}
                </small>
              </span>
              <span className="row-state">
                <small>{text(stateOf(job))}</small>
              </span>
            </li>
          ))}
        </ul>
      </div>
      <p>
        <Link to={`/devices/${String(id)}`} className="button quiet">
          <Icon name="computer" />
          {text("moved.open", { device: device.name })}
        </Link>
      </p>
    </>
  );
}

const stateOf = ({ enabled, held }: Job) => {
  if (enabled) return "moved.on";
  if (held === undefined) return "job.paused";
  return held === "restoring" ? "moved.off" : "moved.held";
};

const isWell = (result: CommandResult) =>
  result.result === "done" || (result.result === "restored" && result.failed === 0);

function Far({ entry, result }: { entry: Restore | null; result: CommandResult | null }) {
  if (result?.result === "failed") {
    return (
      <small>
        <Why reason={result.reason} message={result.message} />
      </small>
    );
  }
  if (result?.result === "restored") {
    const { files, kept } = result;
    const facts = [
      ...(files > 0 || kept === 0
        ? [bytes(result.bytes), text("browse.files.some", { count: count(files) })]
        : []),
      ...(kept > 0 ? [`${text("restore.kept")}: ${count(kept)}`] : []),
    ];
    return <small>{facts.join(", ")}</small>;
  }
  const progress = entry?.progress;
  if (result !== null || !progress) return null;
  const done = progress.files + progress.kept + progress.failed;
  const { totalFiles } = progress;
  const size = bytes(progress.bytes);
  return (
    <>
      {totalFiles !== null && totalFiles > 0 && (
        <progress
          max={totalFiles}
          value={Math.min(done, totalFiles)}
          aria-label={text("restore")}
        />
      )}
      <small>
        {totalFiles === null
          ? text("restore.progress.count", { done: count(done), size })
          : text("restore.progress.of", { done: count(done), total: count(totalFiles), size })}
      </small>
    </>
  );
}

function RestoreMark({ result, started }: { result: CommandResult | null; started: boolean }) {
  if (result === null) {
    return <StateMark state="running" label={text(started ? "state.running" : "restore.open")} />;
  }
  if (result.result === "failed" || result.result === "cancelled") {
    return <StateMark state={result.result} />;
  }
  const nothingNew = result.result === "restored" && result.files === 0 && result.kept > 0;
  return isWell(result) ? (
    <StateMark state="succeeded" label={text(nothingNew ? "moved.kept" : "moved.back")} />
  ) : (
    <StateMark state="warnings" />
  );
}
