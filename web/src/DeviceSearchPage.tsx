import { useCallback, useState, type SubmitEvent } from "react";

import { fetchDevices, fetchJobs, type Answer, type Device, type Job } from "./api";
import { FileIcon } from "./FileIcon";
import { count } from "./format";
import { FoundList } from "./Found";
import { Icon } from "./Icon";
import { findAddress, Link, navigate, searchAddress } from "./router";
import { useSearches } from "./searching";
import { text } from "./text";
import { ErrorText, PageTitle, Waiting } from "./ui";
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
      <SearchForm device={id} query={query} />
      {value.devices.length > 1 && (
        <p>
          <Link to={findAddress(query)}>{text("find.instead")}</Link>
        </p>
      )}
      {query !== "" && <Search key={query} query={query} {...value} />}
    </>
  );
}

interface SearchFormProps {
  /** Without one it searches all of them. */
  device?: number;
  query: string;
}

/** The field, here, on the page of a computer and on the one for all of them. */
export function SearchForm({ device, query }: SearchFormProps) {
  const [typed, setTyped] = useState(query);
  // Another address, as after going back: the field says what is searched.
  const [asked, setAsked] = useState(query);
  if (asked !== query) {
    setAsked(query);
    setTyped(query);
  }
  const submit = (event: SubmitEvent) => {
    event.preventDefault();
    const wanted = typed.trim();
    if (wanted === "") return;
    const to = device === undefined ? findAddress(wanted) : searchAddress(device, wanted);
    navigate(to, query === "" ? "push" : "replace");
  };
  return (
    <form className="search-form" role="search" onSubmit={submit}>
      <p className="muted">{text(device === undefined ? "find.text" : "search.text")}</p>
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

function Search({ query, device, devices, jobs }: Known & { query: string }) {
  const { parts, running, stop, goOn } = useSearches([device.id], query, PAUSE_AFTER);
  const [part] = parts;
  if (!part) return null;
  const { found, searched, total, incomplete, state, error } = part;
  const far = { done: count(searched), total: count(total) };
  const result =
    found.length > 0
      ? text("browse.search.found", { count: count(found.length) })
      : state === "over"
        ? text("browse.search.none", { query })
        : "";
  const stopped = !running && state !== "over" && error === null;
  return (
    <section className="card browse" aria-label={text("search.results")}>
      <div className="search-state">
        <div>
          {/* Read out once it rests; the counting in between is only for the eye. */}
          <p role="status" aria-busy={running}>
            <strong>{running && result === "" ? text("search.running") : result}</strong>
          </p>
          <small>{total > 0 && text(stopped ? "search.stopped" : "search.progress", far)}</small>
        </div>
        {/* One button for both, so that the focus stays on it. */}
        {state !== "over" && (
          <button
            type="button"
            className="quiet"
            onClick={() => {
              if (running) stop();
              else goOn();
            }}
          >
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
        <ErrorText error={error} />
      </div>
      {found.length > 0 && (
        <FoundList found={found} device={device} devices={devices} jobs={jobs} />
      )}
    </section>
  );
}
