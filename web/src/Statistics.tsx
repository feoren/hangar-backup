import { useCallback, useState, type ReactNode } from "react";

import { fetchStatistics, type Answer, type DayFigures, type Device, type Overview } from "./api";
import { askings, dayMs, localFigures, midnights, serverNow, type Stop } from "./calendar";
import { BarList, ColumnChart, LineChart, type Trend } from "./Charts";
import { bytes, change, count, share, shortDay } from "./format";
import { Icon } from "./Icon";
import { text } from "./text";
import { Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

export const PERIODS = [7, 30, 90] as const;
export type Period = (typeof PERIODS)[number];

const REFRESH_MS = 60_000;

interface PeriodSwitchProps {
  days: Period;
  choose: (days: Period) => void;
}

/** The period of the figures and charts, in the head of their section like a filter. */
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
          {text("chart.days", { count: count(period) })}
        </button>
      ))}
    </div>
  );
}

interface StatisticsProps {
  devices: Device[];
  overview: Overview;
}

/** The figures and charts of the overview, for a period that can be chosen in its head. */
export function Statistics(props: StatisticsProps) {
  const [days, setDays] = useState<Period>(30);
  return (
    <section className="statistics" aria-labelledby="statistics">
      <header className="section-head">
        <h2 id="statistics">{text("statistics")}</h2>
        <PeriodSwitch days={days} choose={setDays} />
      </header>
      {/* Anew for every period: nothing of another one may stand under its name. */}
      <PeriodFigures key={days} days={days} {...props} />
    </section>
  );
}

/** The calendar days of the period and those of the period before it, which the charts compare
 * with; `day` counts from 0 at the first day of the period before. */
interface Split {
  /** The midnights of all those days, and the one after today. */
  stops: Stop[];
  now: DayFigures[];
  before: DayFigures[];
}

/** Twice the period up to today: the first half is the period before. */
async function loadSplit(days: number): Promise<Answer<Split>> {
  const nowMs = serverNow();
  const stops = midnights(nowMs, days * 2);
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
      stops,
      now: figures.filter(({ day }) => day >= days),
      before: figures.filter(({ day }) => day < days),
    },
  };
}

function PeriodFigures({ days, devices, overview }: StatisticsProps & { days: Period }) {
  // Each time anew from the server's clock: a page open over midnight moves on to the new day.
  const load = useCallback(() => loadSplit(days), [days]);
  const { value: split, error } = useLoaded(load, REFRESH_MS);
  return (
    <>
      {error && <Waiting error={error} />}
      <Figures overview={overview} figures={split?.now} />
      {split && <Charts split={split} days={days} devices={devices} />}
    </>
  );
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
  const { stops, now, before } = split;
  if (now.length === 0) return <p className="card empty">{text("chart.empty")}</p>;
  const perDay = Array.from({ length: days }, (_, index) => {
    const day = days + index;
    return {
      label: shortDay(dayMs(stops[day]?.ms ?? 0)),
      own: now.filter((figure) => figure.day === day),
      earlier: before.filter((figure) => figure.day === index),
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
