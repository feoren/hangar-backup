import { useCallback, useState } from "react";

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
import { Alarms } from "./Alarms";
import { serverNow } from "./calendar";
import { ago, bytes } from "./format";
import { Health } from "./Health";
import { Icon } from "./Icon";
import { JobRow } from "./JobRow";
import { Link } from "./router";
import { text } from "./text";
import { ErrorText, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";
import { fetchCheck, fetchCopy } from "./watch";

export interface Everything {
  devices: Device[];
  jobs: Job[];
  overview: OverviewData;
  /** By the server's clock: a browser whose clock is wrong sees the same as any other. */
  nowMs: number;
}

/** Devices, jobs and how they stand, as one answer. */
export async function fetchEverything(): Promise<Answer<Everything>> {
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
      nowMs: serverNow(),
    },
  };
}

export const REFRESH_MS = 3000;
/** Damage and a broken copy last until somebody does something. */
const TROUBLE_REFRESH_MS = 30_000;

export function Overview() {
  const { value, error, reload } = useLoaded(fetchEverything, REFRESH_MS);
  const [adding, setAdding] = useState(false);
  const add = useCallback(() => {
    setAdding(true);
  }, []);
  const close = useCallback(() => {
    setAdding(false);
  }, []);
  if (!value) return <Waiting error={error} />;
  const { devices, overview } = value;
  return (
    <>
      <PageTitle title={text("nav.overview")}>
        {devices.length > 0 && (
          <button type="button" onClick={add}>
            <Icon name="plus" />
            {text("device.add")}
          </button>
        )}
      </PageTitle>
      {error && <Waiting error={error} />}
      {devices.length === 0 ? (
        <Welcome add={add} />
      ) : (
        <>
          <Alarms all={value} reload={reload} />
          <StoreTrouble />
          <Health {...value} />
          <Notices overview={overview} reload={reload} />
          <section className="devices" aria-labelledby="devices">
            <h2 id="devices" className="unseen">
              {text("devices")}
            </h2>
            {devices.map((device) => (
              <section key={device.id} className="device card" aria-label={device.name}>
                <header>
                  <Icon name="computer" />
                  <h3>
                    <Link to={`/devices/${String(device.id)}`}>{device.name}</Link>
                  </h3>
                  <Presence device={device} nowMs={value.nowMs} />
                </header>
                <JobList device={device} all={value} reload={reload} />
              </section>
            ))}
          </section>
          <Storage overview={overview} />
        </>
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

/** The first visit: what happens, in three steps, and the one button that begins it. */
function Welcome({ add }: { add: () => void }) {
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
      <button type="button" onClick={add}>
        <Icon name="plus" />
        {text("device.add")}
      </button>
    </section>
  );
}

export function Presence({ device, nowMs }: { device: Device; nowMs: number }) {
  return (
    <span className="presence" data-online={device.online}>
      {device.online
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
  const own = all.jobs.filter((job) => job.deviceId === device.id);
  if (own.length === 0) {
    return (
      <div className="empty job-none">
        <p>{text("job.none")}</p>
        <Link to={`/devices/${String(device.id)}/new-job`} className="button">
          <Icon name="plus" />
          {text("job.first")}
        </Link>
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

/** What is wrong with the stored backups themselves: without it the page would say all is well. */
function StoreTrouble() {
  const { value: check } = useLoaded(fetchCheck, TROUBLE_REFRESH_MS);
  const { value: copy } = useLoaded(fetchCopy, TROUBLE_REFRESH_MS);
  const damaged = (check?.last?.damaged ?? 0) > 0;
  const copyBroken = copy !== undefined && copy.settings.target !== null && copy.error !== null;
  const troubles = [
    ...(damaged ? (["notices.event.store_damaged"] as const) : []),
    ...(copyBroken ? (["notices.event.copy_failed"] as const) : []),
  ];
  return troubles.map((trouble) => (
    <p key={trouble} className="notice">
      {text(trouble)}. <Link to="/settings">{text("nav.settings")}</Link>
    </p>
  ));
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
