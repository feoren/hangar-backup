import { useCallback, useState, type SubmitEvent } from "react";

import { fetchDevices, fetchJobs, type Answer, type Device, type Job } from "./api";
import { serverNow } from "./calendar";
import { DeviceHead } from "./DeviceHead";
import { FileIcon } from "./FileIcon";
import { count } from "./format";
import { FoundList } from "./Found";
import { NewestBackups } from "./NewestBackups";
import { REFRESH_MS } from "./Overview";
import { useRights } from "./rights";
import { coverAddress, findAddress, Link, navigate, rescueAddress, searchAddress } from "./router";
import { useSearches } from "./searching";
import { text } from "./text";
import { ErrorText, Waiting } from "./ui";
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

/** The files of a computer: one field for every backup, also for what is long gone there, the
 * newest backups to look through, and what to ask before deleting or in an emergency. */
export function DeviceSearchPage({ id, query }: { id: number; query: string }) {
  const load = useCallback(() => loadKnown(id), [id]);
  const { value, error, reload } = useLoaded(load, REFRESH_MS);
  const { manage } = useRights();
  if (!value) return <Waiting error={error} retry={reload} />;
  const { device, devices, jobs } = value;
  return (
    <>
      <DeviceHead device={device} part="files" nowMs={serverNow()} />
      {error && <Waiting error={error} />}
      {jobs.length === 0 ? (
        <p className="card empty">{text("job.none")}</p>
      ) : (
        <section className="card" aria-labelledby="search">
          <h2 id="search">{text("search")}</h2>
          <SearchForm device={id} query={query} />
          {devices.length > 1 && (
            <p>
              <Link to={findAddress(query)}>{text("find.instead")}</Link>
            </p>
          )}
        </section>
      )}
      {query === "" ? (
        <>
          <NewestBackups device={id} />
          <div className="ways">
            {manage && jobs.length > 0 && !device.detached && device.canMeasure && (
              <section className="card" aria-labelledby="cover">
                <h2 id="cover">{text("cover")}</h2>
                <p className="muted">{text("cover.why")}</p>
                <Link to={coverAddress(id)} className="button quiet">
                  {text("cover.choose")}
                </Link>
              </section>
            )}
            {manage && jobs.some((job) => job.image?.disk) && (
              <section className="card" aria-labelledby="rescue">
                <h2 id="rescue">{text("rescue.why")}</h2>
                <p className="muted">{text("rescue.why.text")}</p>
                <Link to={rescueAddress(id)} className="button quiet">
                  {text("rescue.open")}
                </Link>
              </section>
            )}
          </div>
        </>
      ) : (
        <Search key={query} query={query} {...value} />
      )}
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
