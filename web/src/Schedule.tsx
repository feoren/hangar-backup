// When a job runs and what stays: the fields of the form and the sentences about them.

import { useId, useState } from "react";

import {
  METHODS,
  type JobSettings,
  type Kind,
  type Method,
  type Retention,
  type Schedule,
} from "./api";
import { language, text } from "./text";
import { Choice, Field } from "./ui";

const weekday = new Intl.DateTimeFormat(language, { weekday: "short", timeZone: "UTC" });
export const several = new Intl.ListFormat(language, { type: "conjunction", style: "narrow" });
const clock = new Intl.DateTimeFormat(language, { timeStyle: "short", timeZone: "UTC" });

/** Monday to Sunday, as the server counts them. 1 January 2024 was a Monday. */
const DAYS = [0, 1, 2, 3, 4, 5, 6].map((day) => weekday.format(Date.UTC(2024, 0, 1 + day)));

/** The value of an `<input type="time">`. */
export const toTime = (minute: number) =>
  [Math.floor(minute / 60), minute % 60].map((part) => String(part).padStart(2, "0")).join(":");

/** `null` while the time is not typed completely. */
export function toMinute(time: string): number | null {
  const [, hour, minute] = /^(\d{2}):(\d{2})/.exec(time) ?? [];
  return hour === undefined || minute === undefined ? null : Number(hour) * 60 + Number(minute);
}

/** "Mon, Tue, 12:00: Incremental". */
export function sentence({ kind, weekdays, minute }: Schedule): string {
  const days = DAYS.filter((_, day) => weekdays.includes(day));
  const time = clock.format(Date.UTC(2024, 0, 1, 0, minute));
  return `${several.format(days)}, ${time}: ${text(`kind.${kind}`)}`;
}

/** On the page of the job. */
export function ScheduleText({ job }: { job: JobSettings }) {
  const { onConnect } = job;
  if (job.schedules.length === 0 && !onConnect)
    return <p className="muted">{text("schedule.none")}</p>;
  return (
    <ul>
      {job.schedules.map((schedule, index) => (
        <li key={index}>{sentence(schedule)}</li>
      ))}
      {onConnect && <li>{text("connect.text", { hours: onConnect.everyHours })}</li>}
    </ul>
  );
}

const newSchedule = (kind: Kind): Schedule => ({
  kind,
  weekdays: kind === "full" ? [6] : [0, 1, 2, 3, 4, 5],
  minute: 720,
});

interface MethodFieldsProps {
  method: Method;
  /** The job exists: it keeps what it was made with. */
  fixed: boolean;
  change: (method: Method) => void;
}

/** What is made between the full backups: one or the other, never both. */
export function MethodFields({ method, fixed, change }: MethodFieldsProps) {
  return (
    <fieldset>
      <legend>{text("method")}</legend>
      {(fixed ? [method] : METHODS).map((known) => (
        <Choice
          key={known}
          name="method"
          checked={known === method}
          choose={() => {
            change(known);
          }}
          label={text(`kind.${known}`)}
          hint={text(`method.${known}`)}
        />
      ))}
      <small>{text("method.fixed")}</small>
    </fieldset>
  );
}

interface ScheduleFieldsProps {
  method: Method;
  /** Full backups only, as for an image. */
  fullOnly: boolean;
  schedules: Schedule[];
  change: (schedules: Schedule[]) => void;
}

/** Every time of its own, for a plan that none of the simple ones is. */
function ScheduleFields({ method, fullOnly, schedules, change }: ScheduleFieldsProps) {
  // The time fields keep what is typed, so each row needs a name of its own when another one goes.
  const [rows, setRows] = useState(() => schedules.map((_, index) => index));
  const replace = (index: number, next: Partial<Schedule>) => {
    change(schedules.map((old, other) => (other === index ? { ...old, ...next } : old)));
  };
  return (
    <div className="custom-plan">
      {(fullOnly ? (["full"] as const) : (["full", method] as const)).map((kind) => (
        <div key={kind === "full" ? "full" : "between"} className="times">
          <h3>{text(`kind.${kind}`)}</h3>
          {schedules.map(
            (schedule, index) =>
              schedule.kind === kind && (
                <ScheduleRow
                  key={rows[index]}
                  schedule={schedule}
                  change={(next) => {
                    replace(index, next);
                  }}
                  remove={() => {
                    setRows(rows.filter((_, other) => other !== index));
                    change(schedules.filter((_, other) => other !== index));
                  }}
                />
              ),
          )}
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setRows([...rows, Math.max(-1, ...rows) + 1]);
              change([...schedules, newSchedule(kind)]);
            }}
          >
            {text("schedule.add")}
          </button>
        </div>
      ))}
      {!fullOnly && schedules.length > 0 && !schedules.some(({ kind }) => kind === "full") && (
        <p className="notice">{text("schedule.no_full")}</p>
      )}
    </div>
  );
}

/** The simple plans, and one of its own for everything else. */
export type Plan = "daily" | "weekly" | "manual" | "custom";
const PLANS: readonly Plan[] = ["daily", "weekly", "manual", "custom"];

const EVERY_DAY_BUT_SUNDAY = [0, 1, 2, 3, 4, 5];
const SUNDAY = 6;
const NOON = 720;

const longDay = new Intl.DateTimeFormat(language, { weekday: "long", timeZone: "UTC" });
/** Monday first. */
export const LONG_DAYS = [0, 1, 2, 3, 4, 5, 6].map((day) =>
  longDay.format(Date.UTC(2024, 0, 1 + day)),
);

/** Every day but Sunday only what changed, on Sunday everything: as a new job starts. */
export const daily = (method: Method, minute: number): Schedule[] => [
  { kind: method, weekdays: EVERY_DAY_BUT_SUNDAY, minute },
  { kind: "full", weekdays: [SUNDAY], minute },
];

const weekly = (day: number, minute: number): Schedule[] => [
  { kind: "full", weekdays: [day], minute },
];

const EVERY_DAY = [0, 1, 2, 3, 4, 5, 6];

/** For an image, which knows no other kind: a full one every day. */
const dailyFull = (minute: number): Schedule[] => [{ kind: "full", weekdays: EVERY_DAY, minute }];

/**
 * The times of a job that becomes an image: only the full ones stay, and when none was among them,
 * a weekly one at the same time takes their place. Without times it stays a job started by hand.
 */
export function fullOnly(schedules: Schedule[]): Schedule[] {
  const full = schedules.filter(({ kind }) => kind === "full");
  if (schedules.length === 0 || full.length > 0) return full;
  return weekly(SUNDAY, schedules[0]?.minute ?? NOON);
}

/** The times of an image that becomes a job of files again: the plan a new job starts with. */
export const withMethod = (schedules: Schedule[], method: Method): Schedule[] =>
  schedules.length === 0 ? [] : daily(method, schedules[0]?.minute ?? NOON);

const same = (one: number[], other: number[]) =>
  one.length === other.length && one.every((day, index) => day === other[index]);

/** Which simple plan the times are, or `custom` when they are none of them. */
export function planOf(schedules: Schedule[], method: Method, fullOnly = false): Plan {
  const [first, second, ...rest] = schedules;
  if (first === undefined) return "manual";
  if (second === undefined) {
    if (first.kind !== "full") return "custom";
    if (first.weekdays.length === 1) return "weekly";
    return fullOnly && same(first.weekdays, EVERY_DAY) ? "daily" : "custom";
  }
  const isDaily =
    !fullOnly &&
    rest.length === 0 &&
    first.kind === method &&
    second.kind === "full" &&
    first.minute === second.minute &&
    same(first.weekdays, EVERY_DAY_BUT_SUNDAY) &&
    same(second.weekdays, [SUNDAY]);
  return isDaily ? "daily" : "custom";
}

interface PlanFieldsProps {
  method: Method;
  /** Full backups only, as for an image: every day is a full one then. */
  fullOnly?: boolean;
  schedules: Schedule[];
  change: (schedules: Schedule[]) => void;
}

/** When a job runs, as one of a few plain choices; the times of its own only when asked for. */
export function PlanFields({ method, fullOnly = false, schedules, change }: PlanFieldsProps) {
  const [plan, setPlan] = useState(() => planOf(schedules, method, fullOnly));
  const minute = schedules[0]?.minute ?? NOON;
  const day = schedules[0]?.weekdays[0] ?? SUNDAY;
  const everyDay = (at: number) => (fullOnly ? dailyFull(at) : daily(method, at));
  const choose = (next: Plan) => {
    setPlan(next);
    if (next === "daily") change(everyDay(minute));
    if (next === "weekly") change(weekly(SUNDAY, minute));
    if (next === "manual") change([]);
    // The times so far are where a plan of its own starts.
    if (next === "custom" && schedules.length === 0) change(everyDay(minute));
  };
  const at = (typed: number) => {
    change(plan === "daily" ? everyDay(typed) : weekly(day, typed));
  };
  return (
    <div className="plan">
      <div className="plan-choices" role="radiogroup" aria-label={text("schedule")}>
        {PLANS.map((known) => (
          <Choice
            key={known}
            name="plan"
            checked={known === plan}
            choose={() => {
              choose(known);
            }}
            label={text(`plan.${known}`)}
            hint={text(
              fullOnly && known === "daily" ? "plan.daily.full.hint" : `plan.${known}.hint`,
            )}
          />
        ))}
      </div>
      {(plan === "daily" || plan === "weekly") && (
        <div className="plan-time">
          {plan === "weekly" && (
            <div className="field">
              <label htmlFor="plan-day">{text("schedule.day")}</label>
              <select
                id="plan-day"
                value={day}
                onChange={(event) => {
                  change(weekly(Number(event.target.value), minute));
                }}
              >
                {LONG_DAYS.map((name, index) => (
                  <option key={name} value={index}>
                    {name}
                  </option>
                ))}
              </select>
            </div>
          )}
          <div className="field">
            <label htmlFor="plan-time">{text("schedule.time")}</label>
            <input
              key={plan}
              id="plan-time"
              type="time"
              required
              defaultValue={toTime(minute)}
              onChange={(event) => {
                const typed = toMinute(event.target.value);
                if (typed !== null) at(typed);
              }}
            />
          </div>
        </div>
      )}
      {plan === "custom" && (
        <ScheduleFields method={method} fullOnly={fullOnly} schedules={schedules} change={change} />
      )}
      {plan !== "manual" && <small>{text("schedule.hint")}</small>}
    </div>
  );
}

interface ScheduleRowProps {
  schedule: Schedule;
  change: (next: Partial<Schedule>) => void;
  remove: () => void;
}

function ScheduleRow({ schedule, change, remove }: ScheduleRowProps) {
  const error = useId();
  const { weekdays, minute } = schedule;
  const toggle = (day: number) => {
    const others = weekdays.filter((other) => other !== day);
    change({
      weekdays: others.length < weekdays.length ? others : [...others, day].sort((a, b) => a - b),
    });
  };
  return (
    <div className="schedule" role="group" aria-label={sentence(schedule)}>
      <div className="inline">
        <input
          type="time"
          aria-label={text("schedule.time")}
          required
          defaultValue={toTime(minute)}
          onChange={(event) => {
            const typed = toMinute(event.target.value);
            if (typed !== null) change({ minute: typed });
          }}
        />
        <button type="button" className="quiet" onClick={remove}>
          {text("remove")}
        </button>
      </div>
      <div
        className="days"
        role="group"
        aria-label={text("schedule.days")}
        aria-describedby={weekdays.length === 0 ? error : undefined}
      >
        {DAYS.map((name, day) => (
          <label key={name} className="choice">
            <input
              type="checkbox"
              checked={weekdays.includes(day)}
              onChange={() => {
                toggle(day);
              }}
            />
            {name}
          </label>
        ))}
      </div>
      {weekdays.length === 0 && (
        <p id={error} className="error">
          {text("schedule.no_day")}
        </p>
      )}
    </div>
  );
}

const MOST_KEPT = 100_000;

interface RetentionFieldsProps {
  retention: Retention;
  change: (retention: Retention) => void;
}

export function RetentionFields({ retention, change }: RetentionFieldsProps) {
  const number = (value: string) => (value === "" ? null : Number(value));
  const common = { type: "number", min: 1, max: MOST_KEPT, step: 1, inputMode: "numeric" } as const;
  return (
    <fieldset>
      <legend>{text("retention")}</legend>
      <div className="inline">
        <Field
          {...common}
          label={text("retention.last")}
          value={retention.keepLast?.toString() ?? ""}
          change={(value) => {
            change({ ...retention, keepLast: number(value) });
          }}
        />
        <Field
          {...common}
          label={text("retention.days")}
          value={retention.keepDays?.toString() ?? ""}
          change={(value) => {
            change({ ...retention, keepDays: number(value) });
          }}
        />
      </div>
      <small>{text("retention.hint")}</small>
    </fieldset>
  );
}
