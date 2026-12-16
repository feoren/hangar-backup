// Bars that fill the width they get. Everything a bar says when the pointer is on it is in the
// table below as well, for the keyboard and for screen readers.

import type { ReactNode } from "react";

import { text } from "./text";

export type Tone = "accent" | "warn" | "fail";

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

/** The end of the axis: a round number whose half is round too. */
export function roundUp(value: number): number {
  const power = 10 ** Math.floor(Math.log10(Math.max(value, 2)));
  return [1, 2, 4, 10].map((step) => step * power).find((end) => end >= value && end >= 2) ?? value;
}

const percent = (part: number, whole: number) =>
  `${String(whole === 0 ? 0 : (100 * part) / whole)}%`;

interface ChartCardProps {
  title: string;
  /** The number that sums the chart up. */
  figure: string;
  children: ReactNode;
}

function ChartCard({ title, figure, children }: ChartCardProps) {
  return (
    <section className="card chart">
      <header>
        <h3>{title}</h3>
        <p className="figure">{figure}</p>
      </header>
      {children}
    </section>
  );
}

interface ColumnChartProps {
  title: string;
  figure: string;
  series: Series[];
  columns: Column[];
  shown: (value: number) => string;
}

/** Stacked bars, one a day. */
export function ColumnChart({ title, figure, series, columns, shown }: ColumnChartProps) {
  const sums = columns.map(({ values }) => values.reduce((sum, value) => sum + value, 0));
  const end = roundUp(Math.max(...sums));
  const middle = Math.floor(columns.length / 2);
  return (
    <ChartCard title={title} figure={figure}>
      {series.length > 1 && (
        <ul className="legend">
          {series.map(({ name, tone }) => (
            <li key={name} data-tone={tone}>
              {name}
            </li>
          ))}
        </ul>
      )}
      <div className="plot" aria-hidden="true">
        <div className="axis">
          {[end, end / 2, 0].map((value) => (
            <span key={value}>{shown(value)}</span>
          ))}
        </div>
        <div className="columns" data-many={columns.length > 40 || undefined}>
          {columns.map(({ label, values }, index) => (
            <div key={label} className="column" data-side={index < middle ? "start" : "end"}>
              <div className="stack" style={{ height: percent(sums[index] ?? 0, end) }}>
                {series.map(({ name, tone }, part) => {
                  const value = values[part] ?? 0;
                  return (
                    value > 0 && <span key={name} data-tone={tone} style={{ flexGrow: value }} />
                  );
                })}
              </div>
              <div className="tip">
                <strong>{label}</strong>
                {series.map(({ name, tone }, part) => (
                  <span key={name} data-tone={series.length > 1 ? tone : undefined}>
                    {series.length > 1 && `${name}: `}
                    {shown(values[part] ?? 0)}
                  </span>
                ))}
              </div>
            </div>
          ))}
        </div>
        <div className="days-axis">
          <span>{columns[0]?.label}</span>
          <span>{columns[middle]?.label}</span>
          <span>{columns.at(-1)?.label}</span>
        </div>
      </div>
      <details className="data">
        <summary>{text("chart.table")}</summary>
        <DataTable
          series={series}
          rows={columns.filter(({ values }) => values.some((value) => value > 0)).reverse()}
          shown={shown}
        />
      </details>
    </ChartCard>
  );
}

interface DataTableProps {
  series: Series[];
  rows: Column[];
  shown: (value: number) => string;
}

function DataTable({ series, rows, shown }: DataTableProps) {
  return (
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
  );
}

interface BarListProps {
  title: string;
  figure: string;
  rows: { id: number; label: string; value: number }[];
  shown: (value: number) => string;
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
            <span className="track" aria-hidden="true">
              <span style={{ width: percent(value, most) }} />
            </span>
          </li>
        ))}
      </ul>
    </ChartCard>
  );
}
