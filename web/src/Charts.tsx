// Charts that fill the width they get. What a chart says under the pointer it also says to the arrow
// keys and to screen readers, and the table below it holds every value.

import { useId, useState, type KeyboardEvent, type PointerEvent, type ReactNode } from "react";

import { Link } from "./router";
import { text } from "./text";

/** `before` is the period before, a pale bar behind each column; `none` is told, not drawn. */
export type Tone = "accent" | "warn" | "fail" | "before" | "none";

export interface Series {
  name: string;
  tone: Tone;
}

export interface Column {
  /** The day, as the axis names it. */
  label: string;
  /** What the tip and the table say instead, when a column stands for more than a day. */
  name?: string;
  /** One value for each series; `null` for one that nobody measured. */
  values: (number | null)[];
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
  return (
    [1, 2, 4, 6, 8, 10].map((step) => step * power).find((end) => end >= value && end >= 2) ?? value
  );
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

/** The stretches without a gap, each with the index it begins at. */
export function stretches(values: (number | null)[]): { from: number; values: number[] }[] {
  const found: { from: number; values: number[] }[] = [];
  for (const [index, value] of values.entries()) {
    if (value === null) continue;
    const last = found.at(-1);
    if (last && last.from + last.values.length === index) last.values.push(value);
    else found.push({ from: index, values: [value] });
  }
  return found;
}

const percent = (part: number, whole: number) =>
  `${String(whole === 0 ? 0 : (100 * part) / whole)}%`;

interface ChartCardProps {
  title: string;
  /** The number that sums the chart up. */
  figure: string;
  trend?: Trend | null | undefined;
  /** One more sentence, such as an outlook. */
  note?: string | null | undefined;
  children: ReactNode;
}

function ChartCard({ title, figure, trend, note, children }: ChartCardProps) {
  const id = useId();
  return (
    <section className="card chart" aria-labelledby={id}>
      <header>
        <h2 id={id}>{title}</h2>
        <p className="figure">
          {figure}
          {/* The sentence says it already. */}
          {trend?.badge && (
            <span className="change" aria-hidden="true">
              {trend.badge}
            </span>
          )}
        </p>
        {trend && <p className="summary">{trend.sentence}</p>}
        {note && <p className="summary">{note}</p>}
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

/** Which columns the axis names: all of a week, five of a longer period. */
function namedDays(length: number): number[] {
  if (length <= 7) return Array.from({ length }, (_, index) => index);
  return [0, 1, 2, 3, 4].map((step) => Math.round((step * (length - 1)) / 4));
}

type Shown = (value: number) => string;

/** A value in words, also one that is missing. */
const said = (value: number | null | undefined, shown: Shown) =>
  value === null || value === undefined ? text("chart.unmeasured") : shown(value);

const nameOf = (column: Column) => column.name ?? column.label;

interface PlotProps {
  title: string;
  columns: Column[];
  series: Series[];
  /** The upper end of the axis. */
  end: number;
  shown: Shown;
  /** Which kind of mark follows the pointer. */
  kind: "line" | "bars";
  /** The marks, with the column that is looked at. */
  children: (active: number | null) => ReactNode;
}

/** The axes, and one tip for all columns: it follows the pointer, a finger or the arrow keys. */
function Plot({ title, columns, series, end, shown, kind, children }: PlotProps) {
  const [active, setActive] = useState<number | null>(null);
  const last = columns.length - 1;
  // A shorter period may have come since the pointer was last here.
  const at = active === null ? null : Math.min(active, last);
  const column = at === null ? undefined : columns[at];

  const follow = (event: PointerEvent<HTMLDivElement>) => {
    const box = event.currentTarget.getBoundingClientRect();
    if (box.width === 0) return;
    const index = Math.floor(((event.clientX - box.left) / box.width) * columns.length);
    setActive(Math.max(0, Math.min(last, index)));
  };
  const step = (event: KeyboardEvent) => {
    const from = at ?? last;
    const to = {
      ArrowLeft: from - 1,
      ArrowDown: from - 1,
      ArrowRight: from + 1,
      ArrowUp: from + 1,
      PageDown: from - 7,
      PageUp: from + 7,
      Home: 0,
      End: last,
    }[event.key];
    if (event.key === "Escape") setActive(null);
    if (to === undefined) return;
    event.preventDefault();
    setActive(Math.max(0, Math.min(last, to)));
  };
  const spoken = columns[at ?? last];
  return (
    <div className="plot">
      <div className="axis" aria-hidden="true">
        {[end, end / 2, 0].map((value) => (
          <span key={value}>{shown(value)}</span>
        ))}
      </div>
      <div
        className="area"
        data-kind={kind}
        role="slider"
        tabIndex={0}
        aria-label={title}
        aria-valuemin={1}
        aria-valuemax={columns.length}
        aria-valuenow={(at ?? last) + 1}
        aria-valuetext={
          spoken &&
          [
            nameOf(spoken),
            ...series.map(({ name }, part) => `${name}: ${said(spoken.values[part], shown)}`),
          ].join(", ")
        }
        onPointerMove={follow}
        onPointerDown={follow}
        onPointerLeave={(event) => {
          // A finger that lifts leaves the value it asked for.
          if (event.pointerType === "mouse") setActive(null);
        }}
        onFocus={(event) => {
          if (event.currentTarget.matches(":focus-visible")) setActive((now) => now ?? last);
        }}
        onBlur={() => {
          setActive(null);
        }}
        onKeyDown={step}
      >
        <svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
          {[0, 50, 100].map((level) => (
            <line key={level} className="grid" x1="0" x2="100" y1={level} y2={level} />
          ))}
        </svg>
        {children(at)}
        {column && at !== null && (
          <div
            className="tip"
            aria-hidden="true"
            data-side={at < columns.length / 2 ? "start" : "end"}
            style={{ left: percent(at + 0.5, columns.length) }}
          >
            <span className="tip-day">{nameOf(column)}</span>
            {series.map(({ name, tone }, part) => (
              <span key={name} className="tip-line" data-tone={tone}>
                <strong>{said(column.values[part], shown)}</strong> {name}
              </span>
            ))}
          </div>
        )}
      </div>
      <div
        className="days-axis"
        data-many={columns.length > 7 || undefined}
        aria-hidden="true"
        style={{ gridTemplateColumns: `repeat(${String(columns.length)}, minmax(0, 1fr))` }}
      >
        {namedDays(columns.length).map((index) => (
          <span key={index} style={{ gridColumn: String(index + 1) }}>
            {columns[index]?.label}
          </span>
        ))}
      </div>
    </div>
  );
}

/** A second measure beside the drawn one. */
interface Beside {
  name: string;
  values: (number | null)[];
}

interface LineChartProps {
  title: string;
  figure: string;
  note?: string | null;
  /** What the line counts. */
  name: string;
  columns: Column[];
  /** Only told, in the tip and the table: on the same axis it would flatten the line. */
  told?: Beside | null;
  shown: Shown;
}

/** One value for each column as a smooth line with a soft area under it. The line stops where
 * nothing was measured, and a value alone is a dot. */
export function LineChart(props: LineChartProps) {
  const { title, figure, note, name, columns, told = null, shown } = props;
  const fade = useId();
  const values = columns.map(({ values }) => values[0] ?? null);
  const end = roundUp(Math.max(0, ...values.map((value) => value ?? 0)));
  const x = (index: number) => ((index + 0.5) * 100) / columns.length;
  const y = (value: number) => 100 - (100 * value) / end;
  const line = (from: number, part: number[]) =>
    smoothPath(part.map((value, index) => [x(from + index), y(value)]));
  const parts = stretches(values);
  const series: Series[] = [
    { name, tone: "accent" },
    ...(told ? [{ name: told.name, tone: "none" as const }] : []),
  ];
  const all = columns.map((column, index) => ({
    ...column,
    values: [values[index] ?? null, ...(told ? [told.values[index] ?? null] : [])],
  }));
  return (
    <ChartCard title={title} figure={figure} note={note}>
      <Plot title={title} columns={all} series={series} end={end} shown={shown} kind="line">
        {(active) => {
          const value = active === null ? null : (values[active] ?? null);
          return (
            <>
              <svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
                <defs>
                  <linearGradient id={fade} x1="0" x2="0" y1="0" y2="1">
                    <stop offset="0" className="fade-top" />
                    <stop offset="1" className="fade-end" />
                  </linearGradient>
                </defs>
                {active !== null && (
                  <line className="guide" x1={x(active)} x2={x(active)} y1="0" y2="100" />
                )}
                {parts
                  .filter(({ values: part }) => part.length > 1)
                  .map(({ from, values: part }) => (
                    <g key={from}>
                      <path
                        className="fill"
                        d={`${line(from, part)}L${x(from + part.length - 1).toFixed(2)},100L${x(from).toFixed(2)},100Z`}
                        fill={`url(#${fade})`}
                      />
                      <path className="line" d={line(from, part)} />
                    </g>
                  ))}
              </svg>
              {parts
                .filter(({ values: part }) => part.length === 1)
                .map(({ from, values: [only = 0] }) => (
                  <span
                    key={from}
                    className="dot"
                    style={{ left: `${String(x(from))}%`, bottom: percent(only, end) }}
                  />
                ))}
              {active !== null && value !== null && (
                <span
                  className="dot"
                  style={{ left: `${String(x(active))}%`, bottom: percent(value, end) }}
                />
              )}
            </>
          );
        }}
      </Plot>
      <DataDetails series={series} columns={all} shown={shown} />
    </ChartCard>
  );
}

interface ColumnChartProps {
  title: string;
  figure: string;
  trend: Trend | null;
  series: Series[];
  columns: Column[];
  /** The same days of the period before, a pale bar behind; none when it had nothing. */
  before?: Beside | null;
  shown: Shown;
}

/** Thin stacked bars, one for each column, that stand on the line of zero. */
export function ColumnChart(props: ColumnChartProps) {
  const { title, figure, trend, series, columns, before = null, shown } = props;
  const sums = columns.map(({ values }) =>
    values.reduce<number>((sum, value) => sum + (value ?? 0), 0),
  );
  const past = columns.map((_, index) => before?.values[index] ?? 0);
  const end = roundUp(Math.max(...sums, ...past));
  // The period before is a series as well: in the legend, the tip and the table.
  const told: Series[] = before ? [...series, { name: before.name, tone: "before" }] : series;
  const all = before
    ? columns.map((column, index) => ({
        ...column,
        values: [...column.values, before.values[index] ?? null],
      }))
    : columns;
  return (
    <ChartCard title={title} figure={figure} trend={trend}>
      {told.length > 1 && <Legend items={told} />}
      <Plot title={title} columns={all} series={told} end={end} shown={shown} kind="bars">
        {(active) => (
          <div
            className="bars"
            data-many={columns.length > 40 || undefined}
            data-compared={before !== null || undefined}
          >
            {columns.map((column, index) => (
              <div key={index} className="column" data-active={index === active || undefined}>
                {(past[index] ?? 0) > 0 && (
                  <span className="behind" style={{ height: percent(past[index] ?? 0, end) }} />
                )}
                <div className="stack" style={{ height: percent(sums[index] ?? 0, end) }}>
                  {series.map(({ name, tone }, part) => {
                    const value = column.values[part] ?? 0;
                    return (
                      value > 0 && <span key={name} data-tone={tone} style={{ flexGrow: value }} />
                    );
                  })}
                </div>
              </div>
            ))}
          </div>
        )}
      </Plot>
      <DataDetails series={told} columns={all} shown={shown} />
    </ChartCard>
  );
}

interface DataDetailsProps {
  series: Series[];
  columns: Column[];
  shown: Shown;
}

/** The columns with anything, newest first, behind a summary that opens them. */
function DataDetails({ series, columns, shown }: DataDetailsProps) {
  const rows = columns.filter(({ values }) => values.some((value) => (value ?? 0) > 0)).reverse();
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
            {rows.map((column) => (
              <tr key={nameOf(column)}>
                <td>{nameOf(column)}</td>
                {series.map(({ name }, part) => (
                  <td key={name} className="number">
                    {said(column.values[part], shown)}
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
  rows: {
    id: number;
    label: string;
    /** Where the name leads. */
    to: string;
    hint?: string;
    value: number;
  }[];
  shown: Shown;
}

/** Names with a bar each, the longest first. The numbers stand beside them, so no table. */
export function BarList({ title, figure, rows, shown }: BarListProps) {
  const most = Math.max(...rows.map(({ value }) => value));
  const sorted = [...rows].sort((one, other) => other.value - one.value);
  return (
    <ChartCard title={title} figure={figure}>
      <ul className="bar-list">
        {sorted.map(({ id, label, to, hint, value }) => (
          <li key={id}>
            <span className="bar-name">
              <Link to={to}>{label}</Link>
              {hint !== undefined && <small>{hint}</small>}
            </span>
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
