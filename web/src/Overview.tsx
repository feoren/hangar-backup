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
import { ago, bytes, count } from "./format";
import { JobRow } from "./JobRow";
import { Link } from "./router";
import { text } from "./text";
import { ErrorText, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

export interface Everything {
  devices: Device[];
  jobs: Job[];
  overview: OverviewData;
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
      nowMs: Date.now(),
    },
  };
}

export const REFRESH_MS = 3000;

export function Overview() {
  const { value, error, reload } = useLoaded(fetchEverything, REFRESH_MS);
  const [adding, setAdding] = useState(false);
  const close = useCallback(() => {
    setAdding(false);
  }, []);
  if (!value) return <Waiting error={error} />;
  const { devices, overview } = value;
  return (
    <>
      <PageTitle title={text("nav.overview")}>
        {devices.length > 0 && (
          <button
            type="button"
            onClick={() => {
              setAdding(true);
            }}
          >
            {text("device.add")}
          </button>
        )}
      </PageTitle>
      {error && <Waiting error={error} />}
      {devices.length === 0 && (
        <section className="empty">
          <p>{text("overview.empty")}</p>
          <button
            type="button"
            onClick={() => {
              setAdding(true);
            }}
          >
            {text("device.add")}
          </button>
        </section>
      )}
      {devices.map((device) => (
        <section key={device.id} className="device">
          <header>
            <h2>
              <Link to={`/devices/${String(device.id)}`}>{device.name}</Link>
            </h2>
            <Presence device={device} nowMs={value.nowMs} />
          </header>
          <JobList device={device} all={value} reload={reload} />
        </section>
      ))}
      {devices.length > 0 && <Storage overview={overview} reload={reload} />}
      {adding && <AddDevice known={devices} close={close} reload={reload} />}
    </>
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
      <p className="empty">
        {text("job.none")}{" "}
        <Link to={`/devices/${String(device.id)}/new-job`}>{text("job.new")}</Link>
      </p>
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

interface StorageProps {
  overview: OverviewData;
  reload: () => Promise<void>;
}

function Storage({ overview, reload }: StorageProps) {
  const { sending, error, send } = useSending();
  const { storedBytes: stored, freeBytes: free, sourceBytes, snapshots, sweepBlocked } = overview;
  const damaged = sweepBlocked?.snapshotId ?? null;
  return (
    <section className="storage">
      <h2>{text("storage")}</h2>
      {stored !== null && free !== null && (
        <meter
          min={0}
          max={stored + free}
          value={stored}
          aria-label={text("storage.used", { size: bytes(stored) })}
        />
      )}
      <p>
        {stored === null
          ? text("storage.measuring")
          : text("storage.used", { size: bytes(stored) })}
        {free !== null && ` ${text("storage.free", { size: bytes(free) })}`}
      </p>
      <p className="muted">
        {text("storage.holds", { backups: count(snapshots), size: bytes(sourceBytes) })}
      </p>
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
    </section>
  );
}
