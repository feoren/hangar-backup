import { useRef, useState } from "react";

import { fetchDevices, fetchJobs, type Answer, type Device, type Job } from "./api";
import { SearchForm } from "./DeviceSearchPage";
import { count } from "./format";
import { FoundList } from "./Found";
import { Icon } from "./Icon";
import { Link } from "./router";
import { useSearches, type Searched } from "./searching";
import { text } from "./text";
import { ErrorText, PageTitle, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

interface Known {
  devices: Device[];
  jobs: Job[];
}

async function loadKnown(): Promise<Answer<Known>> {
  const [devices, jobs] = await Promise.all([fetchDevices(), fetchJobs()]);
  if (!devices.ok) return devices;
  if (!jobs.ok) return jobs;
  return { ok: true, value: { devices: devices.value, jobs: jobs.value } };
}

/** For a file of which nobody knows any more on which computer it was. */
export function FindPage({ query }: { query: string }) {
  const { value, error, reload } = useLoaded(loadKnown, null);
  if (!value) return <Waiting error={error} retry={reload} />;
  // Without a job there is no backup to look into.
  const searchable = value.devices.filter(({ id }) =>
    value.jobs.some((job) => job.deviceId === id),
  );
  return (
    <>
      <PageTitle title={text("search")} />
      {searchable.length === 0 ? (
        <section className="card empty">
          <p>{text("find.nowhere")}</p>
          <Link to="/" className="button quiet">
            {text("nav.overview")}
          </Link>
        </section>
      ) : (
        <SearchForm query={query} />
      )}
      {query !== "" && searchable.length > 0 && (
        <Everywhere key={query} query={query} searchable={searchable} {...value} />
      )}
    </>
  );
}

/** Fewer than on the page of one computer, where nothing else stands below. */
const REST_AFTER = 50;

function Everywhere({
  query,
  searchable,
  devices,
  jobs,
}: Known & { query: string; searchable: Device[] }) {
  // A computer that is connected in the meantime is found by the next search.
  const [ids] = useState(() => searchable.map(({ id }) => id));
  const { parts, running, now, stop, goOn } = useSearches(ids, query, REST_AFTER);
  const nameOf = (id: number) => devices.find((device) => device.id === id)?.name ?? "";
  const hits = parts.reduce((sum, { found }) => sum + found.length, 0);
  const done = parts.filter(({ state }) => state === "over").length;
  const far = parts.reduce(
    (sum, { state, searched, total }) =>
      sum + (state === "over" ? 1 : total > 0 ? searched / total : 0),
    0,
  );
  const open = parts.some(({ state }) => state === "open");
  const without = parts.filter(({ state, found }) => state === "over" && found.length === 0);
  // Whatever broke off has not looked everywhere, so it does not say that nothing is there.
  const none = without.length === parts.length;
  const result = none
    ? text("browse.search.none", { query })
    : hits > 0
      ? text("browse.search.found", { count: count(hits) })
      : "";
  return (
    <>
      <section className="card browse" aria-label={text("search.results")}>
        <div className="search-state">
          <div>
            {/* Read out once it rests; the counting in between is only for the eye. */}
            <p role="status" aria-busy={running}>
              <strong>{running && result === "" ? text("search.running") : result}</strong>
            </p>
            <small>
              {text(running || !open ? "find.progress" : "find.stopped", {
                done: count(done),
                total: count(parts.length),
              })}
              {now !== undefined && `, ${text("find.now", { name: nameOf(now) })}`}
            </small>
          </div>
          {/* One button for both, so that the focus stays on it. */}
          {done < parts.length && (
            <button
              type="button"
              className="quiet"
              onClick={() => {
                if (running) stop();
                else goOn();
              }}
            >
              {text(running ? "find.stop" : "browse.search.more")}
            </button>
          )}
        </div>
        {running && <progress max={parts.length} value={far} aria-label={text("search.running")} />}
        {without.length > 0 && !none && (
          <p className="muted">
            {text("find.without", {
              names: without.map(({ device }) => nameOf(device)).join(", "),
            })}
          </p>
        )}
      </section>
      {parts.map((one) => {
        const device = devices.find(({ id }) => id === one.device);
        const quiet = one.found.length === 0 && one.error === null && !one.incomplete;
        if (!device || quiet) return null;
        return (
          <FoundThere
            key={one.device}
            part={one}
            device={device}
            devices={devices}
            jobs={jobs.filter((job) => job.deviceId === device.id)}
            goOn={() => {
              goOn(one.device);
            }}
          />
        );
      })}
    </>
  );
}

interface FoundThereProps extends Known {
  part: Searched;
  device: Device;
  goOn: () => void;
}

function FoundThere({ part, device, devices, jobs, goOn }: FoundThereProps) {
  const { found, error, incomplete, state } = part;
  const id = `found-${String(device.id)}`;
  const heading = useRef<HTMLHeadingElement>(null);
  return (
    <section className="card browse" aria-labelledby={id}>
      <header className="found-there">
        <h2 ref={heading} id={id} tabIndex={-1}>
          <Icon name="computer" />
          <Link to={`/devices/${String(device.id)}`}>{device.name}</Link>
        </h2>
        {found.length > 0 && (
          <small>{text("browse.search.found", { count: count(found.length) })}</small>
        )}
      </header>
      {incomplete && <p className="notice">{text("search.incomplete")}</p>}
      <div role="alert">
        <ErrorText error={error} />
      </div>
      {found.length > 0 && (
        <FoundList found={found} device={device} devices={devices} jobs={jobs} />
      )}
      {(state === "full" || state === "failed") && (
        <button
          type="button"
          className="quiet more"
          aria-label={`${text("browse.search.more")}: ${device.name}`}
          onClick={() => {
            // The button is gone while it searches.
            heading.current?.focus();
            goOn();
          }}
        >
          {text("browse.search.more")}
        </button>
      )}
    </section>
  );
}
