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
import { CompareDialog, type Version } from "./Compare";
import { moment } from "./days";
import { useDownload } from "./download";
import { FileIcon } from "./FileIcon";
import { bytes, dateTime } from "./format";
import { lastName, parentOf, shownPath } from "./paths";
import { Content } from "./Preview";
import { RestoreDialog } from "./RestoreDialog";
import { Link, snapshotAddress } from "./router";
import { text } from "./text";
import { TimeSlider } from "./Timeline";
import { belowDevice } from "./trail";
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
  const [comparing, setComparing] = useState<[older: Version, newer: Version] | null>(null);
  const [shownAt, setShownAt] = useState<number | null>(null);
  const { sending, error: failed, send } = useSending();
  if (!value) return <Waiting error={error} retry={reload} />;
  const { versions, more, device, devices, jobs, nowMs } = value;
  const name = shownPath(lastName(path), device.platform);
  const take = async (version: Pick<FileVersion, "snapshotId" | "size">) => {
    const answer = await send(() => fetchRun(version.snapshotId));
    if (answer?.ok) setRestoring({ run: answer.value, size: version.size });
  };
  const compared = versions.map((version) => ({ snapshot: version.snapshotId, ...version }));
  const shown = shownAt ?? versions[0]?.snapshotId ?? null;
  return (
    <>
      <PageTitle title={name} trail={belowDevice(device)} />
      <p className="subtitle muted path-line">
        <code>{shownPath(parentOf(path) ?? path, device.platform)}</code>
      </p>
      <h2 className="runs-title">{text("versions")}</h2>
      {versions.length === 0 ? (
        <p className="card empty">{text("versions.none")}</p>
      ) : (
        <div className="lists">
          {versions.length > 1 && shown !== null && (
            <Through
              versions={versions}
              path={path}
              name={name}
              shown={shown}
              show={setShownAt}
              nowMs={nowMs}
            />
          )}
          <ul className="card rows versions">
            {versions.map((version, index) => (
              <VersionRow
                key={`${String(version.snapshotId)} ${String(index)}`}
                version={version}
                path={path}
                job={
                  jobs.length > 1 ? jobs.find(({ id }) => id === version.jobId)?.name : undefined
                }
                nowMs={nowMs}
                busy={sending}
                take={() => void take(version)}
                shown={versions.length > 1 && version.snapshotId === shown}
                compare={
                  versions.length > 1
                    ? () => {
                        // With the one before it; the oldest with the one after.
                        const at = Math.min(index, versions.length - 2);
                        const [newer, older] = [compared[at], compared[at + 1]];
                        if (older && newer) setComparing([older, newer]);
                      }
                    : undefined
                }
              />
            ))}
          </ul>
        </div>
      )}
      <div role="alert">
        <ErrorText error={failed} />
      </div>
      {more && <p className="muted">{text("versions.more")}</p>}
      {comparing && (
        <CompareDialog
          path={path}
          platform={device.platform}
          older={comparing[0]}
          newer={comparing[1]}
          versions={compared}
          nowMs={nowMs}
          restore={({ snapshot }) => {
            setComparing(null);
            const version = versions.find(({ snapshotId }) => snapshotId === snapshot);
            if (version) void take(version);
          }}
          close={() => {
            setComparing(null);
          }}
        />
      )}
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

interface ThroughProps {
  versions: FileVersion[];
  path: string;
  name: string;
  /** The backup the version is shown from. */
  shown: number;
  show: (snapshot: number) => void;
  nowMs: number;
}

/** The file itself as it was, going through its versions. */
function Through({ versions, path, name, shown, show, nowMs }: ThroughProps) {
  // The one the slider passes, before it is loaded.
  const [passed, setPassed] = useState<number | null>(null);
  const at = passed ?? shown;
  const [seen, loaded] = [at, shown].map((id) =>
    versions.find(({ snapshotId }) => snapshotId === id),
  );
  if (!seen || !loaded) return null;
  return (
    <section className="card through" aria-label={text("timeline")}>
      <p className="through-when">
        <strong>{text("versions.changed", { when: moment(seen.modifiedMs, nowMs) })}</strong>
        <small>{bytes(seen.size)}</small>
      </p>
      <TimeSlider
        stops={versions
          .map(({ snapshotId, modifiedMs }) => ({ id: snapshotId, ms: modifiedMs }))
          .reverse()}
        at={at}
        nowMs={nowMs}
        pass={setPassed}
        rest={(id) => {
          setPassed(null);
          show(id);
        }}
      />
      <div className="preview">
        <Content
          key={shown}
          file={{ snapshot: shown, path, size: loaded.size, backedUpAt: loaded.backedUpAt }}
          name={name}
        />
      </div>
    </section>
  );
}

interface VersionRowProps {
  version: FileVersion;
  path: string;
  /** Named only where there is more than one. */
  job: string | undefined;
  nowMs: number;
  busy: boolean;
  take: () => void;
  /** Whether it is the one the timeline shows. */
  shown: boolean;
  /** With another version, where there is one. */
  compare: (() => void) | undefined;
}

function VersionRow(props: VersionRowProps) {
  const { version, path, job, nowMs, busy, take, shown, compare } = props;
  const href = fileAddress(version.snapshotId, path);
  const download = useDownload(href);
  const changed = moment(version.modifiedMs, nowMs);
  return (
    <li className="row" aria-current={shown || undefined}>
      <span className="row-what">
        <strong>{text("versions.changed", { when: changed })}</strong>
        <small>
          {bytes(version.size)},{" "}
          <Link to={snapshotAddress(version.snapshotId, parentOf(path))}>
            {text("versions.from", { when: dateTime(version.backedUpAt * 1000) })}
          </Link>
          {job !== undefined && `, ${job}`}
        </small>
        {download.said}
      </span>
      <span className="row-action">
        {compare && (
          <button
            type="button"
            className="quiet"
            aria-label={`${text("compare")}, ${changed}`}
            title={text("compare")}
            onClick={compare}
          >
            <FileIcon name="compare" />
          </button>
        )}
        <a
          className="button quiet"
          href={href}
          download={lastName(path)}
          aria-label={`${text("download")}, ${changed}`}
          title={text("download")}
          onClick={download.start}
        >
          <FileIcon name="download" />
        </a>
        <button type="button" className="quiet" disabled={busy} onClick={take}>
          <FileIcon name="restore" />
          {text("restore")}
        </button>
      </span>
    </li>
  );
}
