import { useCallback, useState } from "react";

import {
  fetchDevices,
  fetchFolder,
  fetchRun,
  fileAddress,
  type Answer,
  type Device,
  type ErrorCode,
  type RunDetails,
  type SnapshotEntry,
} from "./api";
import { bytes, count, dateTime } from "./format";
import { isBelow, lastName, shownPath, wayTo } from "./paths";
import { RestoreDialog } from "./RestoreDialog";
import { Link, snapshotAddress } from "./router";
import { StateMark } from "./RunParts";
import { text } from "./text";
import { ErrorText, PageTitle, useLostFocus, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

interface Backup {
  run: RunDetails;
  devices: Device[];
  source: Device;
  /** What the backup starts with. Nothing above is in it. */
  tops: string[];
}

async function fetchBackup(id: number): Promise<Answer<Backup>> {
  const [run, devices, top] = await Promise.all([
    fetchRun(id),
    fetchDevices(),
    fetchFolder(id, null, null),
  ]);
  if (!run.ok) return run;
  if (!devices.ok) return devices;
  if (!top.ok) return top;
  const source = devices.value.find((known) => known.id === run.value.deviceId);
  if (!source) return { ok: false, error: "not_found" };
  const tops = top.value.entries.map((entry) => entry.path);
  return { ok: true, value: { run: run.value, devices: devices.value, source, tops } };
}

export function SnapshotPage({ id, path }: { id: number; path: string | null }) {
  const load = useCallback(() => fetchBackup(id), [id]);
  const { value, error, reload } = useLoaded(load, null);
  const [chosen, setChosen] = useState<string[]>([]);
  const [restoring, setRestoring] = useState(false);
  if (!value) return <Waiting error={error} retry={reload} />;
  const { run, source, devices, tops } = value;
  const steps = path === null ? [] : wayTo(path);
  const toggle = (entry: string) => {
    setChosen((before) =>
      before.includes(entry)
        ? before.filter((other) => other !== entry)
        : [...before.filter((other) => !isBelow(other, entry)), entry],
    );
  };
  return (
    <>
      <PageTitle title={text("backup.title", { job: run.jobName })}>
        <button
          type="button"
          onClick={() => {
            setRestoring(true);
          }}
        >
          {chosen.length === 0
            ? text("restore.all")
            : text("restore.chosen", { count: count(chosen.length) })}
        </button>
      </PageTitle>
      <p className="muted">
        {source.name}, {dateTime(run.startedAt * 1000)}
      </p>
      <p>
        <StateMark state={run.state} />
      </p>
      <nav aria-label={text("picker.way")} className="way">
        <Link to={snapshotAddress(id, null)} current={path === null}>
          {text("backup.top")}
        </Link>
        {steps
          .filter((step) => tops.some((top) => step === top || isBelow(step, top)))
          .map((step) => (
            <Link key={step} to={snapshotAddress(id, step)} current={step === path}>
              {shownPath(tops.includes(step) ? step : lastName(step), source.platform)}
            </Link>
          ))}
      </nav>
      <Folder
        key={path ?? ""}
        snapshot={id}
        path={path}
        source={source}
        chosen={chosen}
        toggle={toggle}
      />
      {restoring && (
        <RestoreDialog
          snapshot={id}
          source={source}
          devices={devices}
          paths={chosen}
          close={() => {
            setRestoring(false);
          }}
        />
      )}
    </>
  );
}

interface FolderProps {
  snapshot: number;
  path: string | null;
  source: Device;
  chosen: string[];
  toggle: (path: string) => void;
}

function Folder({ snapshot, path, source, chosen, toggle }: FolderProps) {
  const load = useCallback(() => fetchFolder(snapshot, path, null), [snapshot, path]);
  const { value, error, reload } = useLoaded(load, null);
  const part = useLostFocus<HTMLDivElement>(value !== undefined);
  const [later, setLater] = useState<{ entries: SnapshotEntry[]; next: string | null }>();
  const [moreError, setMoreError] = useState<ErrorCode | null>(null);
  if (!value) return <Waiting error={error} retry={reload} />;
  const entries = [...value.entries, ...(later?.entries ?? [])];
  const next = later ? later.next : value.next;
  const loadMore = async () => {
    const answer = await fetchFolder(snapshot, path, next);
    setMoreError(answer.ok ? null : answer.error);
    if (!answer.ok) return;
    setLater({
      entries: [...(later?.entries ?? []), ...answer.value.entries],
      next: answer.value.next,
    });
  };
  const label = path === null ? text("backup.top") : shownPath(path, source.platform);
  if (entries.length === 0) {
    return (
      <div ref={part} tabIndex={-1} role="group" aria-label={label}>
        <p className="empty">{text("folder.empty")}</p>
      </div>
    );
  }
  return (
    <>
      <div ref={part} tabIndex={-1} role="group" aria-label={label} className="scroll">
        <table>
          <thead>
            <tr>
              <th scope="col">
                <span className="unseen">{text("choice")}</span>
              </th>
              <th scope="col">{text("name")}</th>
              <th scope="col" className="number">
                {text("stats.size")}
              </th>
              <th scope="col" className="extra">
                {text("file.changed")}
              </th>
              <th scope="col">
                <span className="unseen">{text("download")}</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {entries.map((entry) => {
              // What the backup starts with is named in full.
              const name = shownPath(path === null ? entry.path : entry.name, source.platform);
              const covered = chosen.some((other) => isBelow(entry.path, other));
              return (
                <tr key={entry.path}>
                  <td>
                    <label className="pick">
                      <input
                        type="checkbox"
                        aria-label={text("choose", { name })}
                        checked={covered || chosen.includes(entry.path)}
                        disabled={covered}
                        onChange={() => {
                          toggle(entry.path);
                        }}
                      />
                    </label>
                  </td>
                  <td className="path">
                    {entry.type === "directory" ? (
                      <Link to={snapshotAddress(snapshot, entry.path)}>{name}</Link>
                    ) : (
                      name
                    )}
                    {entry.type === "symlink" && <small>{text("file.link")}</small>}
                  </td>
                  <td className="number">{entry.size !== null && bytes(entry.size)}</td>
                  <td className="extra">{dateTime(entry.modifiedMs)}</td>
                  <td>
                    {entry.type === "file" && (
                      <a href={fileAddress(snapshot, entry.path)} download={entry.name}>
                        {text("download")}
                      </a>
                    )}
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <ErrorText error={moreError} />
      {next !== null && (
        <button type="button" className="quiet" onClick={() => void loadMore()}>
          {text("more")}
        </button>
      )}
    </>
  );
}
