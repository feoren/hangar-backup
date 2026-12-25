import { Fragment, useCallback, useState, type ReactNode } from "react";

import {
  fetchDevices,
  fetchJobs,
  fetchOverview,
  resumeRetention,
  type Answer,
  type Device,
  type Job,
  type Overview as OverviewData,
} from "./api";
import { AddDevice } from "./AddDevice";
import { AgentUpdates } from "./AgentUpdates";
import { Alarms } from "./Alarms";
import { ArrangeDialog } from "./ArrangeDialog";
import { Concerns } from "./Concerns";
import { serverNow } from "./calendar";
import { Computers } from "./Computers";
import { fetchTrials, wrongTrials } from "./ease";
import { ago, bytes } from "./format";
import { Health } from "./Health";
import { Icon } from "./Icon";
import { JobRow } from "./JobRow";
import { rememberedView, rememberView, type Card } from "./overviewView";
import { tabOf } from "./live";
import { ProtectionCheck } from "./ProtectionCheck";
import { useRights } from "./rights";
import { isFirstTime } from "./start";
import { Link } from "./router";
import { cardAddress } from "./settingsCards";
import { text } from "./text";
import { ErrorText, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";
import { ViewDialog } from "./ViewDialog";
import { fetchCopy, fetchDamage, NO_DAMAGE, type Damage } from "./watch";

export interface Everything {
  devices: Device[];
  jobs: Job[];
  overview: OverviewData;
  damage: Damage;
  /** Jobs whose files did not come back right in their last trial. */
  untrusted: ReadonlySet<number>;
  /** By the server's clock: a browser whose clock is wrong sees the same as any other. */
  nowMs: number;
}

/** Devices, jobs and how they stand: all there is for whoever may only look at some of them. */
async function fetchGiven(): Promise<Answer<Everything>> {
  const [devices, jobs, overview] = await Promise.all([
    fetchDevices(),
    fetchJobs(),
    fetchOverview(),
  ]);
  if (!devices.ok) return devices;
  if (!jobs.ok) return jobs;
  if (!overview.ok) return overview;
  return {
    ok: true,
    value: {
      devices: devices.value,
      jobs: jobs.value,
      overview: overview.value,
      damage: NO_DAMAGE,
      untrusted: new Set(),
      nowMs: serverNow(),
    },
  };
}

/** The same, with what the checks of the server found. */
async function fetchEverything(): Promise<Answer<Everything>> {
  const [given, damage, trials] = await Promise.all([fetchGiven(), fetchDamage(), fetchTrials()]);
  if (!given.ok) return given;
  if (!damage.ok) return damage;
  // An older server knows no trials.
  if (!trials.ok && trials.error !== "not_found") return trials;
  return {
    ok: true,
    value: {
      ...given.value,
      damage: damage.value,
      untrusted: new Set(wrongTrials(trials.ok ? trials.value : undefined).map((one) => one.jobId)),
    },
  };
}

const isRunning = ({ overview }: Everything) => overview.running.length > 0;

/** Everything whoever is signed in may see, asked again and again. */
export function useEverything() {
  const { manage } = useRights();
  return useLoaded(manage ? fetchEverything : fetchGiven, REFRESH_MS, isRunning);
}

export const REFRESH_MS = 3000;
/** A broken copy lasts until somebody does something. */
const TROUBLE_REFRESH_MS = 30_000;

interface OverviewProps {
  /** Whether the admin has put the recovery key away. */
  keySaved?: boolean;
}

export function Overview({ keySaved }: OverviewProps) {
  const { manage } = useRights();
  const { value, error, reload } = useEverything();
  const [adding, setAdding] = useState(false);
  const add = useCallback(() => {
    setAdding(true);
  }, []);
  const close = useCallback(() => {
    setAdding(false);
  }, []);
  const [view, setView] = useState(rememberedView);
  const [changing, setChanging] = useState<"view" | "order" | null>(null);
  const changed = () => {
    setChanging(null);
  };
  if (!value) return <Waiting error={error} />;
  const { devices, overview } = value;
  // What has to be done is no card: it stands above them, whatever somebody chose.
  const cards: Partial<Record<Card, ReactNode>> = {
    ...(manage &&
      keySaved !== undefined && {
        protection: <ProtectionCheck {...value} keySaved={keySaved} />,
      }),
    devices: <Computers all={value} compact={view.compact} reload={reload} />,
    ...(manage && { storage: <Storage overview={overview} /> }),
  };
  return (
    <>
      <PageTitle title={text("nav.overview")} tab={tabOf(overview.running)}>
        {devices.length > 0 && (
          <button
            type="button"
            className="quiet"
            aria-haspopup="dialog"
            onClick={() => {
              setChanging("view");
            }}
          >
            <Icon name="view" />
            {text("files.view")}
          </button>
        )}
        {manage && devices.length > 0 && (
          <button type="button" onClick={add}>
            <Icon name="plus" />
            {text("device.add")}
          </button>
        )}
      </PageTitle>
      {error && <Waiting error={error} />}
      {devices.length === 0 ? (
        manage ? (
          <Welcome />
        ) : (
          <NothingGiven />
        )
      ) : (
        <>
          <Alarms all={value} reload={reload} />
          <Concerns all={value} reload={reload} />
          {manage && <CopyTrouble />}
          <Health {...value} />
          {manage && (
            <>
              {isFirstTime(value) && <GoOnStarting />}
              <Notices overview={overview} reload={reload} />
              <AgentUpdates devices={devices} reload={reload} />
            </>
          )}
          {view.order
            .filter((card) => !view.hidden.includes(card))
            .map((card) => (
              <Fragment key={card}>{cards[card]}</Fragment>
            ))}
        </>
      )}
      {changing === "view" && (
        <ViewDialog
          view={view}
          change={(next) => {
            rememberView(next);
            setView(next);
          }}
          cards={view.order.filter((card) => cards[card] !== undefined)}
          arrange={
            manage && devices.length > 1
              ? () => {
                  setChanging("order");
                }
              : undefined
          }
          close={changed}
        />
      )}
      {changing === "order" && (
        <ArrangeDialog
          devices={devices}
          close={changed}
          done={() => {
            changed();
            void reload();
          }}
        />
      )}
      {adding && <AddDevice known={devices} close={close} reload={reload} />}
    </>
  );
}

/** How full the server is, in one line; the rest is on the page of the statistics. */
function Storage({ overview }: { overview: OverviewData }) {
  const { storedBytes: stored, freeBytes: free } = overview;
  return (
    <section className="card storage" aria-labelledby="storage">
      <h2 id="storage">{text("stat.used")}</h2>
      {stored === null ? (
        <p className="muted">{text("storage.measuring")}</p>
      ) : (
        <>
          <p>
            <strong>{bytes(stored)}</strong>{" "}
            {free !== null && (
              <span className="muted">{text("storage.free", { size: bytes(free) })}</span>
            )}
          </p>
          {free !== null && (
            <meter
              min={0}
              max={stored + free}
              value={stored}
              aria-label={text("storage.used", { size: bytes(stored) })}
            />
          )}
        </>
      )}
      <Link to="/statistics" className="button quiet">
        <Icon name="statistics" />
        {text("statistics")}
      </Link>
    </section>
  );
}

/** A member who may not see any computer yet. */
function NothingGiven() {
  return (
    <section className="welcome card" aria-labelledby="welcome">
      <img src={`${import.meta.env.BASE_URL}logo.svg`} alt="" width={56} height={56} />
      <h2 id="welcome">{text("given.none")}</h2>
      <p>{text("given.none.text")}</p>
    </section>
  );
}

/** The first visit: what happens, in three steps, and the one button that begins it. */
function Welcome() {
  return (
    <section className="welcome card" aria-labelledby="welcome">
      <img src={`${import.meta.env.BASE_URL}logo.svg`} alt="" width={56} height={56} />
      <h2 id="welcome">{text("welcome.title")}</h2>
      <p>{text("overview.empty")}</p>
      <ol className="welcome-steps">
        <li>{text("welcome.install")}</li>
        <li>{text("welcome.choose")}</li>
        <li>{text("welcome.done")}</li>
      </ol>
      <Link to="/start" className="button">
        {text("start.begin")}
      </Link>
    </section>
  );
}

/** Computers are there, but nothing is backed up yet. */
function GoOnStarting() {
  return (
    <div className="notice banner still">
      <Icon name="check" />
      <p>{text("start.unfinished")}</p>
      <Link to="/start" className="button">
        {text("start.go_on")}
      </Link>
    </div>
  );
}

export function Presence({ device, nowMs }: { device: Device; nowMs: number }) {
  return (
    <span className="presence" data-online={device.online && !device.detached}>
      {device.detached
        ? text("device.detached")
        : device.online
          ? text("device.online")
          : device.lastSeenAt === null
            ? text("device.offline")
            : text("device.seen", { when: ago(device.lastSeenAt, nowMs) })}
    </span>
  );
}

interface JobListProps {
  device: Device;
  all: Everything;
  reload: () => Promise<void>;
}

export function JobList({ device, all, reload }: JobListProps) {
  const { manage } = useRights();
  const own = all.jobs.filter((job) => job.deviceId === device.id);
  if (own.length === 0) {
    return (
      <div className="empty job-none">
        <p>{text("job.none")}</p>
        {manage && !device.detached && (
          <Link to={`/devices/${String(device.id)}/new-job`} className="button">
            <Icon name="plus" />
            {text("job.first")}
          </Link>
        )}
      </div>
    );
  }
  return (
    <ul className="jobs">
      {own.map((job) => (
        <JobRow key={job.id} job={job} device={device} all={all} reload={reload} />
      ))}
    </ul>
  );
}

/** The backups themselves are fine then, so it stands beside the answer and not in it. */
function CopyTrouble() {
  const { value: copy } = useLoaded(fetchCopy, TROUBLE_REFRESH_MS);
  if (!copy || copy.settings.target === null || copy.error === null) return null;
  return (
    <p className="notice">
      {text("notices.event.copy_failed")}.{" "}
      <Link to={cardAddress("copy")}>{text("nav.settings")}</Link>
    </p>
  );
}

interface NoticesProps {
  overview: OverviewData;
  reload: () => Promise<void>;
}

/** What keeps the server from freeing space. */
function Notices({ overview, reload }: NoticesProps) {
  const { sending, error, send } = useSending();
  const { sweepBlocked } = overview;
  const damaged = sweepBlocked?.snapshotId ?? null;
  return (
    <>
      {overview.retentionHeld && (
        <div className="notice">
          <p>{text("retention.held")}</p>
          <button
            type="button"
            className="quiet"
            disabled={sending}
            onClick={() => void send(resumeRetention).then(reload)}
          >
            {text("retention.resume")}
          </button>
          <ErrorText error={error} />
        </div>
      )}
      {sweepBlocked !== null && (
        <p className="notice">
          {damaged === null ? (
            text("storage.stuck")
          ) : (
            <>
              {text("storage.blocked")}{" "}
              <Link to={`/runs/${String(damaged)}`}>{text("backup.open")}</Link>
            </>
          )}
        </p>
      )}
    </>
  );
}
