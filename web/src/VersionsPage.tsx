import { useCallback, useState } from "react";

import {
  fetchDevices,
  fetchJobs,
  fetchRun,
  fetchVersions,
  fileAddress,
  type Answer,
  type Device,
  type FileVersion,
  type FileVersions,
  type Job,
  type Run,
} from "./api";
import { serverNow } from "./calendar";
import { moment } from "./days";
import { FileIcon } from "./FileIcon";
import { bytes, dateTime } from "./format";
import { lastName, parentOf, shownPath } from "./paths";
import { RestoreDialog } from "./RestoreDialog";
import { Link, snapshotAddress } from "./router";
import { text } from "./text";
import { ErrorText, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

interface Loaded extends FileVersions {
  devices: Device[];
  device: Device;
  jobs: Job[];
  nowMs: number;
}

async function loadVersions(id: number, path: string): Promise<Answer<Loaded>> {
  const [versions, devices, jobs] = await Promise.all([
    fetchVersions(id, path),
    fetchDevices(),
    fetchJobs(),
  ]);
  if (!versions.ok) return versions;
  if (!devices.ok) return devices;
  if (!jobs.ok) return jobs;
  const device = devices.value.find((known) => known.id === id);
  if (!device) return { ok: false, error: "not_found" };
  return {
    ok: true,
    value: {
      ...versions.value,
      devices: devices.value,
      device,
      jobs: jobs.value,
      nowMs: serverNow(),
    },
  };
}

/** Every state of one file over all backups, to look at or to take back. */
export function VersionsPage({ id, path }: { id: number; path: string }) {
  const load = useCallback(() => loadVersions(id, path), [id, path]);
  const { value, error, reload } = useLoaded(load, null);
  const [restoring, setRestoring] = useState<{ run: Run; size: number } | null>(null);
  const { sending, error: failed, send } = useSending();
  if (!value) return <Waiting error={error} retry={reload} />;
  const { versions, more, device, devices, jobs, nowMs } = value;
  const name = shownPath(lastName(path), device.platform);
  const take = async (version: FileVersion) => {
    const answer = await send(() => fetchRun(version.snapshotId));
    if (answer?.ok) setRestoring({ run: answer.value, size: version.size });
  };
  return (
    <>
      <PageTitle title={name} />
      <p className="subtitle muted path-line">
        {device.name}, {shownPath(parentOf(path) ?? path, device.platform)}
      </p>
      <h2 className="runs-title">{text("versions")}</h2>
      {versions.length === 0 ? (
        <p className="card empty">{text("versions.none")}</p>
      ) : (
        <div className="lists">
          <ul className="card rows versions">
            {versions.map((version, index) => {
              const changed = moment(version.modifiedMs, nowMs);
              return (
                <li key={`${String(version.snapshotId)} ${String(index)}`} className="row">
                  <span className="row-what">
                    <strong>{text("versions.changed", { when: changed })}</strong>
                    <small>
                      {bytes(version.size)},{" "}
                      <Link to={snapshotAddress(version.snapshotId, parentOf(path))}>
                        {text("versions.from", { when: dateTime(version.backedUpAt * 1000) })}
                      </Link>
                      {jobs.length > 1 &&
                        `, ${jobs.find((job) => job.id === version.jobId)?.name ?? ""}`}
                    </small>
                  </span>
                  <span className="row-action">
                    <a
                      className="button quiet"
                      href={fileAddress(version.snapshotId, path)}
                      download={lastName(path)}
                      aria-label={`${text("download")}, ${changed}`}
                      title={text("download")}
                    >
                      <FileIcon name="download" />
                    </a>
                    <button
                      type="button"
                      className="quiet"
                      disabled={sending}
                      onClick={() => void take(version)}
                    >
                      <FileIcon name="restore" />
                      {text("versions.restore")}
                    </button>
                  </span>
                </li>
              );
            })}
          </ul>
        </div>
      )}
      <div role="alert">
        <ErrorText error={failed} />
      </div>
      {more && <p className="muted">{text("versions.more")}</p>}
      {restoring && (
        <RestoreDialog
          run={restoring.run}
          source={device}
          devices={devices}
          chosen={[{ path, type: "file", size: restoring.size }]}
          close={() => {
            setRestoring(null);
          }}
        />
      )}
    </>
  );
}
