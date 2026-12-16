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
const several = new Intl.ListFormat(language, { type: "conjunction", style: "narrow" });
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
  if (job.schedules.length === 0) return <p className="muted">{text("schedule.none")}</p>;
  return (
    <>
      <ul>
        {job.schedules.map((schedule, index) => (
          <li key={index}>{sentence(schedule)}</li>
        ))}
      </ul>
      {!job.enabled && <p className="notice">{text("schedule.paused")}</p>}
    </>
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
  schedules: Schedule[];
  enabled: boolean;
  change: (schedules: Schedule[]) => void;
  enable: (enabled: boolean) => void;
}

export function ScheduleFields(props: ScheduleFieldsProps) {
  const { method, schedules, enabled, change, enable } = props;
  // The time fields keep what is typed, so each row needs a name of its own when another one goes.
  const [rows, setRows] = useState(() => schedules.map((_, index) => index));
  const replace = (index: number, next: Partial<Schedule>) => {
    change(schedules.map((old, other) => (other === index ? { ...old, ...next } : old)));
  };
  return (
    <fieldset>
      <legend>{text("schedule")}</legend>
      {schedules.length === 0 ? (
        <p className="muted">{text("schedule.none")}</p>
      ) : (
        <label className="choice">
          <input
            type="checkbox"
            checked={enabled}
            onChange={(event) => {
              enable(event.target.checked);
            }}
          />
          {text("schedule.active")}
        </label>
      )}
      {(["full", method] as const).map((kind) => (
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
      {schedules.length > 0 && (
        <>
          {!schedules.some(({ kind }) => kind === "full") && (
            <p className="notice">{text("schedule.no_full")}</p>
          )}
          <small>{text("schedule.hint")}</small>
        </>
      )}
    </fieldset>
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
