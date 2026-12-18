// Charts that fill the width they get. Everything a chart says when the pointer is on it is in the
// table below as well, for the keyboard and for screen readers.

import { useId, type ReactNode } from "react";

import { text } from "./text";

/** `before` is the period before, behind the line of the chosen one. */
export type Tone = "accent" | "warn" | "fail" | "before";

export interface Series {
  name: string;
  tone: Tone;
}

export interface Column {
  /** The day, as the axis and the table name it. */
  label: string;
  /** One value for each series. */
  values: number[];
}

/** How a figure compares with the period before. */
export interface Trend {
  /** The comparison as a sentence. */
  sentence: string;
  /** The change in short, as "+12 %"; none when it is about the same. */
  badge: string | null;
}

/** The end of the axis: a round number whose half is round too. */
export function roundUp(value: number): number {
  const power = 10 ** Math.floor(Math.log10(Math.max(value, 2)));
  return [1, 2, 4, 10].map((step) => step * power).find((end) => end >= value && end >= 2) ?? value;
}

/** A smooth line through the points that never swings above or below its neighbours, so a day
 * without anything stays at zero. Cubic pieces with harmonic tangents (Fritsch and Butland). */
export function smoothPath(points: [number, number][]): string {
  const at = ([x, y]: [number, number]) => `${x.toFixed(2)},${y.toFixed(2)}`;
  const first = points[0];
  if (first === undefined) return "";
  const slopes = points.slice(1).map(([x, y], index) => {
    const [px, py] = points[index] ?? first;
    return (y - py) / (x - px);
  });
  const tangents = points.map((_, index) => {
    const before = slopes[index - 1];
    const after = slopes[index];
    if (before === undefined) return after ?? 0;
    if (after === undefined) return before;
    return before * after <= 0 ? 0 : (2 * before * after) / (before + after);
  });
  let path = `M${at(first)}`;
  for (let index = 1; index < points.length; index += 1) {
    const [x0, y0] = points[index - 1] ?? first;
    const [x1, y1] = points[index] ?? first;
    const third = (x1 - x0) / 3;
    const m0 = tangents[index - 1] ?? 0;
    const m1 = tangents[index] ?? 0;
    path += `C${at([x0 + third, y0 + m0 * third])} ${at([x1 - third, y1 - m1 * third])} ${at([x1, y1])}`;
  }
  return path;
}

const percent = (part: number, whole: number) =>
  `${String(whole === 0 ? 0 : (100 * part) / whole)}%`;

interface ChartCardProps {
  title: string;
  /** The number that sums the chart up. */
  figure: string;
  trend?: Trend | null | undefined;
  children: ReactNode;
}

function ChartCard({ title, figure, trend, children }: ChartCardProps) {
  return (
    <section className="card chart">
      <header>
        <div>
          <h3>{title}</h3>
          {trend && <p className="summary">{trend.sentence}</p>}
        </div>
        <p className="figure">
          {figure}
          {/* The sentence says it already. */}
          {trend?.badge && (
            <span className="change" aria-hidden="true">
              {trend.badge}
            </span>
          )}
        </p>
      </header>
      {children}
    </section>
  );
}

function Legend({ items }: { items: Series[] }) {
  return (
    <ul className="legend">
      {items.map(({ name, tone }) => (
        <li key={name} data-tone={tone}>
          {name}
        </li>
      ))}
    </ul>
  );
}

/** Which days the axis names: all of a week, five of a longer period. */
function namedDays(length: number): number[] {
  if (length <= 7) return Array.from({ length }, (_, index) => index);
  return [0, 1, 2, 3, 4].map((step) => Math.round((step * (length - 1)) / 4));
}

function axes({ end, columns, shown }: { end: number; columns: Column[]; shown: Shown }) {
  return {
    values: (
      <div className="axis">
        {[end, end / 2, 0].map((value) => (
          <span key={value}>{shown(value)}</span>
        ))}
      </div>
    ),
    days: (
      <div
        className="days-axis"
        style={{ gridTemplateColumns: `repeat(${String(columns.length)}, minmax(0, 1fr))` }}
      >
        {namedDays(columns.length).map((index) => (
          <span key={index} style={{ gridColumn: String(index + 1) }}>
            {columns[index]?.label}
          </span>
        ))}
      </div>
    ),
  };
}

type Shown = (value: number) => string;

/** The text of a day under the pointer. */
function Tip({ column, series, shown }: { column: Column; series: Series[]; shown: Shown }) {
  return (
    <div className="tip">
      <strong>{column.label}</strong>
      {series.map(({ name, tone }, part) => (
        <span key={name} data-tone={series.length > 1 ? tone : undefined}>
          {series.length > 1 && `${name}: `}
          {shown(column.values[part] ?? 0)}
        </span>
      ))}
    </div>
  );
}

interface LineChartProps {
  title: string;
  figure: string;
  trend: Trend | null;
  /** What the line counts. */
  name: string;
  columns: Column[];
  /** The same days of the period before, as a pale line behind; none when it had nothing. */
  before: { name: string; values: number[] } | null;
  shown: Shown;
}

/** One value a day as a smooth line with a soft area under it. */
export function LineChart({ title, figure, trend, name, columns, before, shown }: LineChartProps) {
  const fade = useId();
  const values = columns.map(({ values }) => values[0] ?? 0);
  const end = roundUp(Math.max(...values, ...(before?.values ?? [])));
  const middle = Math.floor(columns.length / 2);
  const x = (index: number) => ((index + 0.5) * 100) / columns.length;
  const y = (value: number) => 100 - (100 * value) / end;
  const line = smoothPath(values.map((value, index) => [x(index), y(value)]));
  const area = `${line}L${x(columns.length - 1).toFixed(2)},100L${x(0).toFixed(2)},100Z`;
  const pale = before && smoothPath(before.values.map((value, index) => [x(index), y(value)]));
  // The period before counts as a second series: in the tip, in the legend and in the table.
  const series: Series[] = before
    ? [
        { name, tone: "accent" },
        { name: before.name, tone: "before" },
      ]
    : [{ name, tone: "accent" }];
  const both = before
    ? columns.map((column, index) => ({
        ...column,
        values: [values[index] ?? 0, before.values[index] ?? 0],
      }))
    : columns;
  const scales = axes({ end, columns, shown });
  return (
    <ChartCard title={title} figure={figure} trend={trend}>
      {before && <Legend items={series} />}
      <div className="plot" aria-hidden="true">
        {scales.values}
        <div className="area">
          <svg viewBox="0 0 100 100" preserveAspectRatio="none">
            <defs>
              <linearGradient id={fade} x1="0" x2="0" y1="0" y2="1">
                <stop offset="0" className="fade-top" />
                <stop offset="1" className="fade-end" />
              </linearGradient>
            </defs>
            {[0, 50, 100].map((level) => (
              <line key={level} className="grid" x1="0" x2="100" y1={level} y2={level} />
            ))}
            {pale && <path className="before" d={pale} />}
            <path className="fill" d={area} fill={`url(#${fade})`} />
            <path className="line" d={line} />
          </svg>
          <div className="columns">
            {both.map((column, index) => (
              <div
                key={column.label}
                className="column"
                data-side={index < middle ? "start" : "end"}
              >
                <span className="dot" style={{ bottom: percent(values[index] ?? 0, end) }} />
                <Tip column={column} series={series} shown={shown} />
              </div>
            ))}
          </div>
        </div>
        {scales.days}
      </div>
      <DataDetails series={series} columns={both} shown={shown} />
    </ChartCard>
  );
}

interface ColumnChartProps {
  title: string;
  figure: string;
  trend: Trend | null;
  series: Series[];
  columns: Column[];
  shown: Shown;
}

/** Thin stacked bars, one a day, each on a pale track of the full height. */
export function ColumnChart({ title, figure, trend, series, columns, shown }: ColumnChartProps) {
  const sums = columns.map(({ values }) => values.reduce((sum, value) => sum + value, 0));
  const end = roundUp(Math.max(...sums));
  const middle = Math.floor(columns.length / 2);
  const scales = axes({ end, columns, shown });
  return (
    <ChartCard title={title} figure={figure} trend={trend}>
      {series.length > 1 && <Legend items={series} />}
      <div className="plot" aria-hidden="true">
        {scales.values}
        <div className="columns bars" data-many={columns.length > 40 || undefined}>
          {columns.map((column, index) => (
            <div key={column.label} className="column" data-side={index < middle ? "start" : "end"}>
              <div className="track">
                <div className="stack" style={{ height: percent(sums[index] ?? 0, end) }}>
                  {series.map(({ name, tone }, part) => {
                    const value = column.values[part] ?? 0;
                    return (
                      value > 0 && <span key={name} data-tone={tone} style={{ flexGrow: value }} />
                    );
                  })}
                </div>
              </div>
              <Tip column={column} series={series} shown={shown} />
            </div>
          ))}
        </div>
        {scales.days}
      </div>
      <DataDetails series={series} columns={columns} shown={shown} />
    </ChartCard>
  );
}

interface DataDetailsProps {
  series: Series[];
  columns: Column[];
  shown: Shown;
}

/** The days with anything, newest first, behind a summary that opens them. */
function DataDetails({ series, columns, shown }: DataDetailsProps) {
  const rows = columns.filter(({ values }) => values.some((value) => value > 0)).reverse();
  return (
    <details className="data">
      <summary>{text("chart.table")}</summary>
      <div className="scroll">
        <table>
          <thead>
            <tr>
              <th scope="col">{text("chart.day")}</th>
              {series.map(({ name }) => (
                <th key={name} scope="col" className="number">
                  {name}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map(({ label, values }) => (
              <tr key={label}>
                <td>{label}</td>
                {series.map(({ name }, part) => (
                  <td key={name} className="number">
                    {shown(values[part] ?? 0)}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </details>
  );
}

interface BarListProps {
  title: string;
  figure: string;
  rows: { id: number; label: string; value: number }[];
  shown: Shown;
}

/** Names with a bar each, the longest first. The numbers stand beside them, so no table. */
export function BarList({ title, figure, rows, shown }: BarListProps) {
  const most = Math.max(...rows.map(({ value }) => value));
  const sorted = [...rows].sort((one, other) => other.value - one.value);
  return (
    <ChartCard title={title} figure={figure}>
      <ul className="bar-list">
        {sorted.map(({ id, label, value }) => (
          <li key={id}>
            <span className="bar-name">{label}</span>
            <span className="number">{shown(value)}</span>
            <span className="bar-track" aria-hidden="true">
              <span style={{ width: percent(value, most) }} />
            </span>
          </li>
        ))}
      </ul>
    </ChartCard>
  );
}
