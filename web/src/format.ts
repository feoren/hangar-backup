// Numbers, sizes and times in the reader's language.

import { language } from "./text";

const UNITS = ["byte", "kilobyte", "megabyte", "gigabyte", "terabyte", "petabyte"] as const;

export function bytes(count: number, per = ""): string {
  let [value, unit] = [count, 0];
  while (value >= 1000 && unit < UNITS.length - 1) {
    value /= 1000;
    unit += 1;
  }
  return new Intl.NumberFormat(language, {
    style: "unit",
    unit: `${UNITS[unit] ?? "byte"}${per}`,
    maximumFractionDigits: value < 10 && unit > 0 ? 1 : 0,
  }).format(value);
}

/** "12 MB/s". */
export const speed = (perSecond: number) => bytes(perSecond, "-per-second");

export const count = (value: number) => new Intl.NumberFormat(language).format(value);

/** A number somebody shall not take for exact: its first two digits. */
export function roughly(value: number): number {
  const step = 10 ** Math.max(0, Math.floor(Math.log10(Math.max(1, value))) - 1);
  return Math.round(value / step) * step;
}

/** How long something takes, as people say it: "5 minutes", "2 hours", "3 days". */
export function roughTime(seconds: number): string {
  const minutes = Math.max(1, Math.round(seconds / 60));
  const [value, unit] =
    minutes < 90
      ? [minutes < 10 ? minutes : Math.round(minutes / 5) * 5, "minute"]
      : minutes < 36 * 60
        ? [Math.round(minutes / 60), "hour"]
        : [Math.round(minutes / 1440), "day"];
  return new Intl.NumberFormat(language, { style: "unit", unit, unitDisplay: "long" }).format(
    value,
  );
}

const moment = new Intl.DateTimeFormat(language, { dateStyle: "medium", timeStyle: "short" });
const day = new Intl.DateTimeFormat(language, { dateStyle: "medium" });

export const dateTime = (ms: number) => moment.format(ms);
export const date = (ms: number) => day.format(ms);

const STEPS = [
  ["day", 86_400],
  ["hour", 3600],
  ["minute", 60],
] as const;

/** "3 hours ago". */
export function ago(seconds: number, nowMs: number): string {
  const relative = new Intl.RelativeTimeFormat(language, { numeric: "auto" });
  const passed = Math.max(0, Math.round(nowMs / 1000) - seconds);
  for (const [unit, length] of STEPS) {
    if (passed >= length) return relative.format(-Math.floor(passed / length), unit);
  }
  return relative.format(0, "second");
}

/** Minutes and seconds, with hours when there are any. */
export function duration(seconds: number): string {
  const whole = Math.max(0, Math.round(seconds));
  const parts = [Math.floor(whole / 3600), Math.floor(whole / 60) % 60, whole % 60];
  const shown = parts[0] === 0 ? parts.slice(1) : parts;
  return shown
    .map((part, index) => (index === 0 ? String(part) : String(part).padStart(2, "0")))
    .join(":");
}

/** 0.938 as "93 %": never more than it is. The small step keeps 0.29 from turning into 28.99. */
export const share = (part: number) =>
  new Intl.NumberFormat(language, { style: "percent" }).format(Math.floor(part * 100 + 1e-9) / 100);

const short = new Intl.DateTimeFormat(language, {
  day: "numeric",
  month: "short",
  timeZone: "UTC",
});

/** A day counted in milliseconds from 1970 in UTC, without its year. */
export const shortDay = (ms: number) => short.format(ms);

/** A change as "+12 %" or "−8 %", cut towards zero like `share`. */
export const change = (part: number) =>
  new Intl.NumberFormat(language, { style: "percent", signDisplay: "exceptZero" }).format(
    Math.trunc(part * 100 + Math.sign(part) * 1e-9) / 100,
  );

/** "in 8 months", "in 30 seconds". */
export const inTime = (amount: number, unit: "second" | "minute" | "hour" | "day" | "month") =>
  new Intl.RelativeTimeFormat(language, { numeric: "always" }).format(amount, unit);

/** "in 40 seconds", "in 8 minutes": never sooner than it is. */
export function inSeconds(seconds: number): string {
  if (seconds < 90) return inTime(seconds, "second");
  return seconds < 5_400
    ? inTime(Math.ceil(seconds / 60), "minute")
    : inTime(Math.ceil(seconds / 3_600), "hour");
}

/** "0.2.0" of "0.2.0-57": the build says which state was built, the rest what it can do. */
export const release = (version: string) => version.split("-")[0] ?? version;
