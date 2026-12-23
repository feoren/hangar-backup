import { useCallback, useState } from "react";

import {
  fetchDevices,
  fetchJobs,
  fetchOverview,
  fetchStatistics,
  fetchStorage,
  type Answer,
  type DayFigures,
  type Device,
  type Job,
  type Overview,
  type StorageDay,
  type StorageFigures,
} from "./api";
import { askings, dayMs, localFigures, midnights, serverNow, type Stop } from "./calendar";
import { BarList, ColumnChart, LineChart, type Trend } from "./Charts";
import { bytes, change, count, inTime, share, shortDay } from "./format";
import { Icon } from "./Icon";
import { grouped, outlook, type Outlook } from "./outlook";
import { text } from "./text";
import { PageTitle, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

export const PERIODS = [7, 30, 90, 365] as const;
export type Period = (typeof PERIODS)[number];

/** The server counts at most a year, so a year has no period before it to compare with. */
const compared = (days: number) => days * 2 <= 365;

const REFRESH_MS = 60_000;
const DAY_MS = 86_400_000;

interface PeriodSwitchProps {
  days: Period;
  choose: (days: Period) => void;
}

/** The period of all figures and charts, once in the head of the page. */
function PeriodSwitch({ days, choose }: PeriodSwitchProps) {
  return (
    <div className="segments" role="group" aria-label={text("chart.range")}>
      <Icon name="calendar" />
      {PERIODS.map((period) => (
        <button
          key={period}
          type="button"
          aria-pressed={period === days}
          onClick={() => {
            choose(period);
          }}
        >
          {period === 365 ? text("chart.year") : text("chart.days", { count: count(period) })}
        </button>
      ))}
    </div>
  );
}

/** The calendar days of the period and those of the period before it, which the charts compare
 * with; `day` counts from 0 at the first day of each. */
interface Split {
  /** The midnights of the days of the period. */
  stops: Stop[];
  now: DayFigures[];
  before: DayFigures[];
}

async function loadSplit(days: number): Promise<Answer<Split>> {
  const nowMs = serverNow();
  // Twice the period up to today: the first half is the period before.
  const skipped = compared(days) ? days : 0;
  const stops = midnights(nowMs, skipped + days);
  const asked = askings(stops, nowMs);
  const answers = await Promise.all(asked.map(({ days, offset }) => fetchStatistics(days, offset)));
  const answered = new Map<number, DayFigures[]>();
  for (const [index, answer] of answers.entries()) {
    if (!answer.ok) return answer;
    const offset = asked[index]?.offset;
    if (offset !== undefined) answered.set(offset, answer.value);
  }
  const figures = localFigures(stops, answered);
  return {
    ok: true,
    value: {
      stops: stops.slice(skipped, skipped + days),
      now: figures
        .filter(({ day }) => day >= skipped)
        .map((figure) => ({ ...figure, day: figure.day - skipped })),
      before: figures.filter(({ day }) => day < skipped),
    },
  };
}

interface Loaded {
  days: number;
  split: Split;
  storage: StorageFigures;
  devices: Device[];
  jobs: Job[];
  overview: Overview;
}

async function loadAll(days: number): Promise<Answer<Loaded>> {
  const offset = -new Date(serverNow()).getTimezoneOffset();
  const [split, storage, devices, jobs, overview] = await Promise.all([
    loadSplit(days),
    fetchStorage(days, offset),
    fetchDevices(),
    fetchJobs(),
    fetchOverview(),
  ]);
  if (!split.ok) return split;
  if (!storage.ok) return storage;
  if (!devices.ok) return devices;
  if (!jobs.ok) return jobs;
  if (!overview.ok) return overview;
  return {
    ok: true,
    value: {
      days,
      split: split.value,
      storage: storage.value,
      devices: devices.value,
      jobs: jobs.value,
      overview: overview.value,
    },
  };
}

export function StatisticsPage() {
  const [days, setDays] = useState<Period>(30);
  // Each time anew from the server's clock: a page open over midnight moves on to the new day.
  const load = useCallback(() => loadAll(days), [days]);
  const { value, error } = useLoaded(load, REFRESH_MS);
  return (
    <>
      <PageTitle title={text("statistics")}>
        <PeriodSwitch days={days} choose={setDays} />
      </PageTitle>
      {(error ?? !value) && <Waiting error={error} />}
      {value && (value.days === days || !error) && (
        // The figures of the period before stay, paler, until those of the new one are here. If they
        // do not come, nothing stays that belongs to another period than the one chosen.
        <div className="statistics" data-stale={value.days !== days || undefined}>
          <Tiles {...value} />
          <Charts {...value} />
        </div>
      )}
    </>
  );
}

const sum = (figures: DayFigures[], of: (figure: DayFigures) => number) =>
  figures.reduce((total, figure) => total + of(figure), 0);
const complete = (figure: DayFigures) => figure.succeeded;
const withGaps = (figure: DayFigures) => figure.warnings;
const tried = (figure: DayFigures) => figure.succeeded + figure.warnings + figure.failed;
const uploaded = (figure: DayFigures) => figure.bytesUploaded;

function Tiles({ overview, split, devices, jobs }: Loaded) {
  const { storedBytes: stored, sourceBytes: source, snapshots } = overview;
  const worked = sum(split.now, complete);
  const gaps = sum(split.now, withGaps);
  const all = sum(split.now, tried);
  const saved = stored === null || source === 0 ? null : Math.max(0, source - stored);
  return (
    <dl className="tiles">
      <Tile
        label={text("stat.success")}
        value={all === 0 ? null : share(worked / all)}
        hint={
          all === 0
            ? text("chart.empty")
            : text(gaps > 0 ? "stat.success.gaps" : "stat.success.hint", {
                good: count(worked),
                all: count(all),
                gaps: count(gaps),
              })
        }
      />
      <Tile
        label={text("stat.backups")}
        value={count(snapshots)}
        hint={text("stat.backups.hint", { jobs: jobs.length, devices: devices.length })}
      />
      <Tile
        label={text("stat.saved")}
        value={saved === null ? null : share(saved / source)}
        hint={
          stored === null
            ? text("storage.measuring")
            : saved === null
              ? text("runs.none")
              : text("stat.saved.hint", { stored: bytes(stored), source: bytes(source) })
        }
      />
    </dl>
  );
}

/** One figure; `null` when there is nothing to count. */
function Tile({ label, value, hint }: { label: string; value: string | null; hint: string }) {
  return (
    <div className="card tile">
      <dt>{label}</dt>
      <dd className="figure">{value ?? <span className="nothing">{text("stat.none")}</span>}</dd>
      <dd className="hint">{hint}</dd>
    </div>
  );
}

/** How much more or less there was than in the period before; nothing without one to compare. */
export function trend(now: number, before: number, days: number): Trend | null {
  if (before === 0) return null;
  const part = (now - before) / before;
  const period = { count: count(days) };
  if (Math.abs(part) < 0.01) return { sentence: text("chart.same", period), badge: null };
  return {
    sentence: text(part > 0 ? "chart.more" : "chart.less", {
      ...period,
      share: share(Math.abs(part)),
    }),
    badge: change(part),
  };
}

const OUTLOOKS: Record<Outlook["when"], (outlook: Outlook) => string> = {
  years: () => text("stat.outlook.years"),
  months: ({ days }) => text("stat.outlook", { when: inTime(Math.round(days / 30.4), "month") }),
  days: ({ days }) => text("stat.outlook", { when: inTime(Math.max(1, Math.round(days)), "day") }),
};

function Charts({ days, split, storage, devices, jobs, overview }: Loaded) {
  const { stops, now, before } = split;
  // A year is drawn in weeks: a line of 365 days says less than one of 52.
  const groups = grouped(days, days > 90 ? 7 : 1);
  const names = groups.map(({ from, length }) => {
    const label = shortDay(dayMs(stops[from]?.ms ?? 0));
    return {
      label,
      ...(length > 1 ? { name: text("chart.from", { count: count(length), day: label }) } : {}),
    };
  });
  const within = ({ from, length }: { from: number; length: number }, figures: DayFigures[]) =>
    figures.filter(({ day }) => day >= from && day < from + length);
  const weekly = days > 90;

  const measured = stops.map(({ ms }) => {
    const calendarDay = dayMs(ms) / DAY_MS;
    return storage.days.find(({ day }) => day === calendarDay);
  });
  // How full it was at the end of each group.
  const held = groups.map(({ from, length }) =>
    measured
      .slice(from, from + length)
      .filter((day) => day !== undefined)
      .at(-1),
  );
  const [newNow, newBefore] = [sum(now, uploaded), sum(before, uploaded)];
  const [runsNow, runsBefore] = [sum(now, tried), sum(before, tried)];
  const deviceName = (id: number) => devices.find((device) => device.id === id)?.name;
  const jobRows = storage.jobs.flatMap((entry) => {
    const job = jobs.find(({ id }) => id === entry.jobId);
    if (!job) return [];
    const backups = text("chart.jobs.hint", {
      count: entry.snapshots,
      size: bytes(entry.latestBytes),
    });
    return [
      {
        id: job.id,
        label: job.name,
        to: `/jobs/${String(job.id)}`,
        hint: devices.length > 1 ? `${deviceName(job.deviceId) ?? ""}, ${backups}` : backups,
        value: entry.bytesUploaded,
      },
    ];
  });
  return (
    <div className="charts">
      <Storage overview={overview} days={storage.days} held={held} names={names} />
      {now.length === 0 ? (
        <p className="card empty wide">{text("chart.empty")}</p>
      ) : (
        <>
          <ColumnChart
            title={text(weekly ? "chart.new.week" : "chart.new")}
            figure={bytes(newNow)}
            trend={trend(newNow, newBefore, days)}
            series={[{ name: text("stats.uploaded"), tone: "accent" }]}
            columns={groups.map((group, index) => ({
              ...(names[index] ?? { label: "" }),
              values: [sum(within(group, now), uploaded)],
            }))}
            before={
              newBefore === 0
                ? null
                : {
                    name: text("chart.before", { count: count(days) }),
                    values: groups.map((group) => sum(within(group, before), uploaded)),
                  }
            }
            shown={bytes}
          />
          <ColumnChart
            title={text(weekly ? "chart.results.week" : "chart.results")}
            figure={count(runsNow)}
            trend={trend(runsNow, runsBefore, days)}
            series={[
              { name: text("state.succeeded"), tone: "accent" },
              { name: text("state.warnings"), tone: "warn" },
              { name: text("state.failed"), tone: "fail" },
            ]}
            columns={groups.map((group, index) => ({
              ...(names[index] ?? { label: "" }),
              values: [
                sum(within(group, now), (figure) => figure.succeeded),
                sum(within(group, now), withGaps),
                sum(within(group, now), (figure) => figure.failed),
              ],
            }))}
            shown={count}
          />
          {jobRows.length > 0 && (
            <BarList
              title={text("chart.jobs")}
              figure={bytes(jobRows.reduce((total, { value }) => total + value, 0))}
              rows={jobRows}
              shown={bytes}
            />
          )}
          {devices.length > 1 && (
            <BarList
              title={text("chart.devices")}
              figure={bytes(newNow)}
              rows={devices.map(({ id, name }) => ({
                id,
                label: name,
                to: `/devices/${String(id)}`,
                value: sum(
                  now.filter((figure) => figure.deviceId === id),
                  uploaded,
                ),
              }))}
              shown={bytes}
            />
          )}
        </>
      )}
    </div>
  );
}

interface StorageProps {
  overview: Overview;
  days: StorageDay[];
  held: (StorageDay | undefined)[];
  names: { label: string; name?: string }[];
}

/** How full the server is, over the period and now. */
function Storage({ overview, days, held, names }: StorageProps) {
  const { storedBytes: stored, freeBytes: free } = overview;
  const ahead = outlook(days, free);
  const now = stored === null ? text("storage.measuring") : bytes(stored);
  if (days.length === 0) {
    return (
      <section className="card chart wide">
        <header>
          <h2>{text("stat.used")}</h2>
          {stored !== null && <p className="figure">{now}</p>}
        </header>
        <p className="muted">
          {text(stored === null ? "storage.measuring" : "chart.storage.none")}
        </p>
      </section>
    );
  }
  const room = held.map((day) => day?.freeBytes ?? null);
  return (
    <div className="wide">
      <LineChart
        title={text("stat.used")}
        figure={now}
        note={[
          free === null ? null : text("storage.free", { size: bytes(free) }),
          ahead && OUTLOOKS[ahead.when](ahead),
        ]
          .filter((part) => part !== null)
          .join(" ")}
        name={text("chart.stored")}
        columns={names.map((name, index) => ({
          ...name,
          values: [held[index]?.storedBytes ?? null],
        }))}
        told={
          room.some((value) => value !== null) ? { name: text("chart.free"), values: room } : null
        }
        shown={bytes}
      />
    </div>
  );
}
