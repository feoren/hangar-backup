// Which backups the history shows. The choice stands in the address, so a link, a reload and the
// way back keep it.

import { useCallback, useId, useRef } from "react";

import { fetchDevices, fetchJobs, type Answer, type Device, type Job } from "./api";
import { historyAddress, navigate, RUN_RESULTS, type RunFilter, type RunResult } from "./router";
import { text } from "./text";
import { useLoaded } from "./useLoaded";

export const ALL_RUNS: RunFilter = { device: null, job: null, result: null };

export const isFiltered = ({ device, job, result }: RunFilter) =>
  device !== null || job !== null || result !== null;

/** The address is where somebody already is: the way back leads off the page, not through every
 * choice. */
const show = (filter: RunFilter) => {
  navigate(historyAddress(filter), "replace");
};

interface Known {
  devices: Device[];
  jobs: Job[];
}

async function fetchKnown(): Promise<Answer<Known>> {
  const [devices, jobs] = await Promise.all([fetchDevices(), fetchJobs()]);
  if (!devices.ok) return devices;
  if (!jobs.ok) return jobs;
  return { ok: true, value: { devices: devices.value, jobs: jobs.value } };
}

interface PickProps {
  label: string;
  all: string;
  value: string | null;
  options: { value: string; label: string }[];
  choose: (value: string | null) => void;
}

function Pick({ label, all, value, options, choose }: PickProps) {
  const id = useId();
  const isKnown = value === null || options.some((option) => option.value === value);
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <select
        id={id}
        value={value ?? ""}
        onChange={(event) => {
          choose(event.target.value === "" ? null : event.target.value);
        }}
      >
        <option value="">{all}</option>
        {options.map((option) => (
          <option key={option.value} value={option.value}>
            {option.label}
          </option>
        ))}
        {/* From an old link: it stays visible, so nobody wonders why nothing is shown. */}
        {!isKnown && <option value={value}>{text("filter.gone")}</option>}
      </select>
    </div>
  );
}

const RESULTS: Record<RunResult, string> = {
  trouble: text("filter.trouble"),
  complete: text("state.succeeded"),
};

export function HistoryFilter({ filter }: { filter: RunFilter }) {
  const load = useCallback(() => fetchKnown(), []);
  const { value: known } = useLoaded(load, null);
  const part = useRef<HTMLDivElement>(null);
  if (!known) return null;
  const { devices, jobs } = known;
  const offered =
    filter.device === null ? jobs : jobs.filter(({ deviceId }) => deviceId === filter.device);
  // Two computers often have a job of the same name.
  const nameOf = (job: Job) => {
    const device = devices.find(({ id }) => id === job.deviceId);
    return filter.device === null && device ? `${job.name} (${device.name})` : job.name;
  };
  const id = (value: string | null) => (value === null ? null : Number(value));
  return (
    <div
      ref={part}
      className="history-filter"
      role="group"
      aria-label={text("filter")}
      tabIndex={-1}
    >
      <Pick
        label={text("device")}
        all={text("filter.all.devices")}
        value={filter.device === null ? null : String(filter.device)}
        options={devices.map((device) => ({ value: String(device.id), label: device.name }))}
        choose={(value) => {
          const device = id(value);
          const job = jobs.find((one) => one.id === filter.job);
          // A job of another computer would leave nothing to show.
          const fits = device === null || job?.deviceId === device;
          show({ ...filter, device, job: fits ? filter.job : null });
        }}
      />
      <Pick
        label={text("job")}
        all={text("filter.all.jobs")}
        value={filter.job === null ? null : String(filter.job)}
        options={offered.map((job) => ({ value: String(job.id), label: nameOf(job) }))}
        choose={(value) => {
          show({ ...filter, job: id(value) });
        }}
      />
      <Pick
        label={text("filter.result")}
        all={text("filter.all.results")}
        value={filter.result}
        options={RUN_RESULTS.map((value) => ({ value, label: RESULTS[value] }))}
        choose={(value) => {
          show({ ...filter, result: RUN_RESULTS.find((one) => one === value) ?? null });
        }}
      />
      {isFiltered(filter) && (
        <button
          type="button"
          className="quiet"
          onClick={() => {
            // This button goes with the choice.
            part.current?.focus();
            show(ALL_RUNS);
          }}
        >
          {text("filter.clear")}
        </button>
      )}
    </div>
  );
}
