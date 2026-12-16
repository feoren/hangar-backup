import { useCallback, useState, type ReactNode } from "react";

import { fetchStatistics, type DayFigures, type Device, type Overview } from "./api";
import { BarList, ColumnChart } from "./Charts";
import { bytes, count, share, shortDay } from "./format";
import { text } from "./text";
import { Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

const PERIODS = [7, 30, 90] as const;
const REFRESH_MS = 60_000;

/** Minutes this clock is ahead of UTC. */
const offset = () => -new Date().getTimezoneOffset();

interface StatisticsProps {
  devices: Device[];
  overview: Overview;
}

/** The figures and charts of the overview for a period the reader chooses. */
export function Statistics({ devices, overview }: StatisticsProps) {
  const [days, setDays] = useState<(typeof PERIODS)[number]>(30);
  return (
    <section className="statistics">
      <header>
        <h2>{text("statistics")}</h2>
        <div className="segments" role="group" aria-label={text("chart.range")}>
          {PERIODS.map((period) => (
            <button
              key={period}
              type="button"
              aria-pressed={period === days}
              onClick={() => {
                setDays(period);
              }}
            >
              {text("chart.days", { count: count(period) })}
            </button>
          ))}
        </div>
      </header>
      {/* Anew for every period: nothing of another one may stand under its name. */}
      <Period key={days} days={days} devices={devices} overview={overview} />
    </section>
  );
}

function Period({ days, devices, overview }: StatisticsProps & { days: number }) {
  const load = useCallback(() => fetchStatistics(days, offset()), [days]);
  const { value, error } = useLoaded(load, REFRESH_MS);
  return (
    <>
      {error && <Waiting error={error} />}
      <Figures overview={overview} figures={value} />
      {value && <Charts figures={value} days={days} devices={devices} />}
    </>
  );
}

const sum = (figures: DayFigures[], of: (figure: DayFigures) => number) =>
  figures.reduce((total, figure) => total + of(figure), 0);
const good = (figure: DayFigures) => figure.succeeded + figure.warnings;

/** `figures` is `undefined` while they are asked for. */
function Figures({ overview, figures }: { overview: Overview; figures: DayFigures[] | undefined }) {
  const { storedBytes: stored, freeBytes: free, sourceBytes: source, snapshots } = overview;
  const worked = sum(figures ?? [], good);
  const all = worked + sum(figures ?? [], (figure) => figure.failed);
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
      <dd className="muted">{children}</dd>
    </div>
  );
}

const DAY_MS = 86_400_000;

interface ChartsProps {
  figures: DayFigures[];
  days: number;
  devices: Device[];
}

function Charts({ figures, days, devices }: ChartsProps) {
  // Read once: a chart that stays open over midnight gets the new day with the next visit.
  const [nowMs] = useState(() => Date.now());
  if (figures.length === 0) return <p className="card empty">{text("chart.empty")}</p>;
  const today = Math.max(
    Math.floor((nowMs + offset() * 60_000) / DAY_MS),
    ...figures.map(({ day }) => day),
  );
  const perDay = Array.from({ length: days }, (_, index) => {
    const day = today - days + 1 + index;
    return { label: shortDay(day * DAY_MS), own: figures.filter((figure) => figure.day === day) };
  });
  const uploaded = (figure: DayFigures) => figure.bytesUploaded;
  return (
    <div className="charts">
      <ColumnChart
        title={text("chart.new")}
        figure={bytes(sum(figures, uploaded))}
        series={[{ name: text("stats.uploaded"), tone: "accent" }]}
        columns={perDay.map(({ label, own }) => ({ label, values: [sum(own, uploaded)] }))}
        shown={bytes}
      />
      <ColumnChart
        title={text("chart.results")}
        figure={count(sum(figures, (figure) => good(figure) + figure.failed))}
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
          figure={bytes(sum(figures, uploaded))}
          rows={devices.map(({ id, name }) => ({
            id,
            label: name,
            value: sum(
              figures.filter((figure) => figure.deviceId === id),
              uploaded,
            ),
          }))}
          shown={bytes}
        />
      )}
    </div>
  );
}
