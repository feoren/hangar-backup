import { useCallback, useState, type ReactNode } from "react";

import { fetchStatistics, type DayFigures, type Device, type Overview } from "./api";
import { BarList, ColumnChart, LineChart, type Trend } from "./Charts";
import { bytes, change, count, share, shortDay } from "./format";
import { Icon } from "./Icon";
import { text } from "./text";
import { Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

export const PERIODS = [7, 30, 90] as const;
export type Period = (typeof PERIODS)[number];

const REFRESH_MS = 60_000;
const DAY_MS = 86_400_000;

/** Minutes this clock is ahead of UTC. */
const offset = () => -new Date().getTimezoneOffset();

interface PeriodSwitchProps {
  days: Period;
  choose: (days: Period) => void;
}

/** The period of the figures and charts, at the top of the page like a filter. */
export function PeriodSwitch({ days, choose }: PeriodSwitchProps) {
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
          {text("chart.days", { count: count(period) })}
        </button>
      ))}
    </div>
  );
}

interface StatisticsProps {
  days: Period;
  devices: Device[];
  overview: Overview;
}

/** The figures and charts of the overview for the chosen period. */
export function Statistics(props: StatisticsProps) {
  return (
    <section className="statistics">
      <h2 className="unseen">{text("statistics")}</h2>
      {/* Anew for every period: nothing of another one may stand under its name. */}
      <PeriodFigures key={props.days} {...props} />
    </section>
  );
}

/** The days of the period and those of the period before it, which the charts compare with. */
interface Split {
  today: number;
  now: DayFigures[];
  before: DayFigures[];
}

function PeriodFigures({ days, devices, overview }: StatisticsProps) {
  // Twice as long: the second half is the period before.
  const load = useCallback(() => fetchStatistics(days * 2, offset()), [days]);
  const { value, error } = useLoaded(load, REFRESH_MS);
  // Read once: a chart that stays open over midnight gets the new day with the next visit.
  const [nowMs] = useState(() => Date.now());
  const split = value && splitPeriod(value, days, nowMs);
  return (
    <>
      {error && <Waiting error={error} />}
      <Figures overview={overview} figures={split?.now} />
      {split && <Charts split={split} days={days} devices={devices} />}
    </>
  );
}

function splitPeriod(figures: DayFigures[], days: number, nowMs: number): Split {
  const today = Math.max(
    Math.floor((nowMs + offset() * 60_000) / DAY_MS),
    ...figures.map(({ day }) => day),
  );
  const first = today - days + 1;
  return {
    today,
    now: figures.filter(({ day }) => day >= first),
    before: figures.filter(({ day }) => day < first),
  };
}

const sum = (figures: DayFigures[], of: (figure: DayFigures) => number) =>
  figures.reduce((total, figure) => total + of(figure), 0);
const good = (figure: DayFigures) => figure.succeeded + figure.warnings;
const tried = (figure: DayFigures) => good(figure) + figure.failed;
const uploaded = (figure: DayFigures) => figure.bytesUploaded;

/** `figures` is `undefined` while they are asked for. */
function Figures({ overview, figures }: { overview: Overview; figures: DayFigures[] | undefined }) {
  const { storedBytes: stored, freeBytes: free, sourceBytes: source, snapshots } = overview;
  const worked = sum(figures ?? [], good);
  const all = sum(figures ?? [], tried);
  const saved = stored === null || source === 0 ? null : Math.max(0, source - stored);
  return (
    <dl className="tiles">
      <Tile label={text("stat.used")} value={stored === null ? "…" : bytes(stored)}>
        {stored !== null && free !== null && (
          <meter
            min={0}
            max={stored + free}
            value={stored}
            aria-label={text("storage.used", { size: bytes(stored) })}
          />
        )}
        {stored === null
          ? text("storage.measuring")
          : free !== null && text("storage.free", { size: bytes(free) })}
      </Tile>
      <Tile label={text("stat.backups")} value={count(snapshots)}>
        {text("stat.backups.hint", { size: bytes(source) })}
      </Tile>
      <Tile
        label={text("stat.saved")}
        value={stored === null ? "…" : saved === null ? "0" : share(saved / source)}
      >
        {saved !== null && text("stat.saved.hint", { size: bytes(saved) })}
      </Tile>
      <Tile
        label={text("stat.success")}
        value={figures === undefined ? "…" : all === 0 ? "0" : share(worked / all)}
      >
        {figures !== undefined &&
          text("stat.success.hint", { good: count(worked), all: count(all) })}
      </Tile>
    </dl>
  );
}

interface TileProps {
  label: string;
  value: string;
  children: ReactNode;
}

function Tile({ label, value, children }: TileProps) {
  return (
    <div className="card tile">
      <dt>{label}</dt>
      <dd className="figure">{value}</dd>
      <dd className="hint">{children}</dd>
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

interface ChartsProps {
  split: Split;
  days: number;
  devices: Device[];
}

function Charts({ split, days, devices }: ChartsProps) {
  const { today, now, before } = split;
  if (now.length === 0) return <p className="card empty">{text("chart.empty")}</p>;
  const perDay = Array.from({ length: days }, (_, index) => {
    const day = today - days + 1 + index;
    return {
      label: shortDay(day * DAY_MS),
      own: now.filter((figure) => figure.day === day),
      earlier: before.filter((figure) => figure.day === day - days),
    };
  });
  const [newNow, newBefore] = [sum(now, uploaded), sum(before, uploaded)];
  const [runsNow, runsBefore] = [sum(now, tried), sum(before, tried)];
  return (
    <div className="charts">
      <LineChart
        title={text("chart.new")}
        figure={bytes(newNow)}
        trend={trend(newNow, newBefore, days)}
        name={text("stats.uploaded")}
        columns={perDay.map(({ label, own }) => ({ label, values: [sum(own, uploaded)] }))}
        before={
          newBefore === 0
            ? null
            : {
                name: text("chart.before", { count: count(days) }),
                values: perDay.map(({ earlier }) => sum(earlier, uploaded)),
              }
        }
        shown={bytes}
      />
      <ColumnChart
        title={text("chart.results")}
        figure={count(runsNow)}
        trend={trend(runsNow, runsBefore, days)}
        series={[
          { name: text("state.succeeded"), tone: "accent" },
          { name: text("state.warnings"), tone: "warn" },
          { name: text("state.failed"), tone: "fail" },
        ]}
        columns={perDay.map(({ label, own }) => ({
          label,
          values: [
            sum(own, (figure) => figure.succeeded),
            sum(own, (figure) => figure.warnings),
            sum(own, (figure) => figure.failed),
          ],
        }))}
        shown={count}
      />
      {devices.length > 1 && (
        <BarList
          title={text("chart.devices")}
          figure={bytes(newNow)}
          rows={devices.map(({ id, name }) => ({
            id,
            label: name,
            value: sum(
              now.filter((figure) => figure.deviceId === id),
              uploaded,
            ),
          }))}
          shown={bytes}
        />
      )}
    </div>
  );
}
