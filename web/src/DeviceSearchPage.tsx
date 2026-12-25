import { useCallback, useEffect, useState, type SubmitEvent } from "react";

import {
  fetchDevices,
  fetchJobs,
  fetchRun,
  fileAddress,
  type Answer,
  type Device,
  type ErrorCode,
  type Job,
  type Run,
} from "./api";
import { searchDevice, zipAddress, type DeviceSearch, type FoundFile } from "./ease";
import { useDownload } from "./download";
import { FileIcon } from "./FileIcon";
import { FileRow, SaveLink } from "./FileRow";
import { bytes, count, dateTime } from "./format";
import { Icon } from "./Icon";
import { lastName, parentOf, shownPath } from "./paths";
import { PreviewDialog, type PreviewFile } from "./Preview";
import { RestoreDialog } from "./RestoreDialog";
import { Link, navigate, searchAddress, snapshotAddress, versionsAddress } from "./router";
import type { Picked } from "./selection";
import { text } from "./text";
import { ErrorText, PageTitle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";
import { MAX_SEARCH_CHARS } from "./wire";

interface Known {
  device: Device;
  devices: Device[];
  jobs: Job[];
}

async function loadKnown(id: number): Promise<Answer<Known>> {
  const [devices, jobs] = await Promise.all([fetchDevices(), fetchJobs()]);
  if (!devices.ok) return devices;
  if (!jobs.ok) return jobs;
  const device = devices.value.find((known) => known.id === id);
  if (!device) return { ok: false, error: "not_found" };
  const own = jobs.value.filter((job) => job.deviceId === id);
  return { ok: true, value: { device, devices: devices.value, jobs: own } };
}

/** One field for every backup of a computer, also for files that are long gone there. */
export function DeviceSearchPage({ id, query }: { id: number; query: string }) {
  const load = useCallback(() => loadKnown(id), [id]);
  const { value, error, reload } = useLoaded(load, null);
  if (!value) return <Waiting error={error} retry={reload} />;
  return (
    <>
      <PageTitle title={text("search")} />
      <p className="subtitle">
        <Icon name="computer" />
        <Link to={`/devices/${String(id)}`}>{value.device.name}</Link>
      </p>
      <SearchForm key={query} device={id} query={query} />
      {query !== "" && <Search key={`found ${query}`} query={query} {...value} />}
    </>
  );
}

/** The field, here and on the page of a computer. */
export function SearchForm({ device, query }: { device: number; query: string }) {
  const [typed, setTyped] = useState(query);
  const submit = (event: SubmitEvent) => {
    event.preventDefault();
    const wanted = typed.trim();
    if (wanted !== "") navigate(searchAddress(device, wanted), query === "" ? "push" : "replace");
  };
  return (
    <form className="search-form" role="search" onSubmit={submit}>
      <p className="muted">{text("search.text")}</p>
      <div className="search-line">
        <div className="search">
          <FileIcon name="search" size={18} />
          <input
            type="search"
            aria-label={text("search.name")}
            placeholder={text("search.name")}
            value={typed}
            maxLength={MAX_SEARCH_CHARS}
            required
            enterKeyHint="search"
            onChange={(event) => {
              setTyped(event.target.value);
            }}
          />
        </div>
        <button type="submit">{text("search.submit")}</button>
      </div>
    </form>
  );
}

/** After so many the search waits: whoever typed one letter gets no endless list. */
const PAUSE_AFTER = 200;

interface Progress extends DeviceSearch {
  state: "running" | "stopped" | "over";
}

const START: Progress = {
  found: [],
  next: null,
  searched: 0,
  total: 0,
  incomplete: false,
  state: "running",
};

/** Asks for one part after the other until it is through, somebody stops it or it has a lot. */
function useSearch(device: number, query: string) {
  const [progress, setProgress] = useState(START);
  const [error, setError] = useState<ErrorCode | null>(null);
  const [pause, setPause] = useState(PAUSE_AFTER);
  const { state, next } = progress;
  const running = state === "running" && error === null;
  useEffect(() => {
    if (!running) return;
    let current = true;
    void searchDevice(device, query, next).then((answer) => {
      if (!current) return;
      if (!answer.ok) {
        setError(answer.error);
        return;
      }
      const part = answer.value;
      setProgress((before) => {
        const known = new Set(before.found.map(({ path }) => path));
        const found = [...before.found, ...part.found.filter(({ path }) => !known.has(path))];
        const over = part.next === null;
        return {
          ...part,
          found,
          incomplete: before.incomplete || part.incomplete,
          state: over ? "over" : found.length >= pause ? "stopped" : "running",
        };
      });
    });
    return () => {
      current = false;
    };
  }, [running, device, query, next, pause]);
  return {
    ...progress,
    running,
    error,
    stop: () => {
      setProgress((before) => ({ ...before, state: "stopped" }));
    },
    goOn: () => {
      setError(null);
      setPause(progress.found.length + PAUSE_AFTER);
      setProgress((before) => ({ ...before, state: "running" }));
    },
  };
}

function Search({ query, device, devices, jobs }: Known & { query: string }) {
  const { found, searched, total, incomplete, state, running, error, stop, goOn } = useSearch(
    device.id,
    query,
  );
  const [preview, setPreview] = useState<{ files: PreviewFile[]; start: number } | null>(null);
  const [restoring, setRestoring] = useState<{ run: Run; chosen: Picked[] } | null>(null);
  const { sending, error: failed, send } = useSending();
  const take = async (snapshot: number, picked: Picked) => {
    const answer = await send(() => fetchRun(snapshot));
    if (answer?.ok) setRestoring({ run: answer.value, chosen: [picked] });
  };
  const open = (one: FoundFile) => {
    const files = found.filter(({ type }) => type === "file");
    setPreview({
      files: files.map(({ snapshotId, path, size, backedUpAt }) => ({
        snapshot: snapshotId,
        path,
        size,
        backedUpAt,
      })),
      start: files.indexOf(one),
    });
  };
  const far = { done: count(searched), total: count(total) };
  const result =
    found.length > 0
      ? text("browse.search.found", { count: count(found.length) })
      : state === "over"
        ? text("browse.search.none", { query })
        : "";
  return (
    <section className="card browse" aria-label={text("search.results")}>
      <div className="search-state">
        <div>
          {/* Read out once it rests; the counting in between is only for the eye. */}
          <p role="status" aria-busy={running}>
            <strong>{running && result === "" ? text("search.running") : result}</strong>
          </p>
          <small>
            {total > 0 && text(state === "stopped" ? "search.stopped" : "search.progress", far)}
          </small>
        </div>
        {/* One button for both, so that the focus stays on it. */}
        {state !== "over" && (
          <button type="button" className="quiet" onClick={running ? stop : goOn}>
            {text(running ? "cancel" : "browse.search.more")}
          </button>
        )}
      </div>
      {running && (
        <progress
          max={Math.max(1, total)}
          value={total === 0 ? undefined : searched}
          aria-label={text("search.running")}
        />
      )}
      {incomplete && (
        <p className="notice" role="status">
          {text("search.incomplete")}
        </p>
      )}
      <div role="alert">
        <ErrorText error={error ?? failed} />
      </div>
      {found.length > 0 && (
        <ul className="entries">
          {found.map((one) => (
            <FoundRow
              key={one.path}
              one={one}
              device={device}
              job={jobs.length > 1 ? jobs.find((job) => job.id === one.jobId)?.name : undefined}
              busy={sending}
              open={() => {
                open(one);
              }}
              take={() => void take(one.snapshotId, one)}
            />
          ))}
        </ul>
      )}
      {preview && (
        <PreviewDialog
          {...preview}
          source={device}
          restore={({ snapshot, path, size }) => {
            setPreview(null);
            void take(snapshot, { path, type: "file", size });
          }}
          close={() => {
            setPreview(null);
          }}
        />
      )}
      {restoring && (
        <RestoreDialog
          {...restoring}
          source={device}
          devices={devices}
          close={() => {
            setRestoring(null);
          }}
        />
      )}
    </section>
  );
}

interface FoundRowProps {
  one: FoundFile;
  device: Device;
  /** Named only where there is more than one. */
  job: string | undefined;
  busy: boolean;
  open: () => void;
  take: () => void;
}

function FoundRow({ one, device, job, busy, open, take }: FoundRowProps) {
  const { path, type, size, snapshotId, inNewest } = one;
  const href = type === "file" ? fileAddress(snapshotId, path) : zipAddress(snapshotId, path);
  const download = useDownload(href);
  const name = shownPath(lastName(path), device.platform);
  const folder = parentOf(path);
  const facts = [
    size !== null && bytes(size),
    text("versions.from", { when: dateTime(one.backedUpAt * 1000) }),
    job,
  ].filter((fact) => fact !== false && fact !== undefined);
  return (
    <FileRow
      type={type}
      name={name}
      to={type === "directory" ? snapshotAddress(snapshotId, path) : undefined}
      open={type === "file" ? open : undefined}
      mark={
        <>
          <span className="change-kind" data-what={inNewest ? "there" : "removed"}>
            {text(inNewest ? "search.there" : "search.gone")}
          </span>
          {download.said}
        </>
      }
      actions={
        <>
          {type === "file" && (
            <Link
              to={versionsAddress(device.id, path)}
              className="button quiet download"
              label={text("versions.of", { name })}
              title={text("versions.of", { name })}
            >
              <Icon name="versions" />
            </Link>
          )}
          {type !== "symlink" && (
            <SaveLink
              href={href}
              download={type === "file" ? lastName(path) : `${lastName(path)}.zip`}
              label={text(type === "file" ? "browse.download" : "zip.of", { name })}
              zip={type === "directory"}
              start={download.start}
            />
          )}
          <button
            type="button"
            className="quiet take"
            disabled={busy}
            aria-label={`${text("restore")}: ${name}`}
            onClick={take}
          >
            <FileIcon name="restore" />
            <span>{text("restore")}</span>
          </button>
        </>
      }
    >
      {folder !== null && (
        <>
          <Link to={snapshotAddress(snapshotId, folder)} className="entry-place">
            {shownPath(folder, device.platform)}
          </Link>
          {", "}
        </>
      )}
      {facts.join(", ")}
    </FileRow>
  );
}
