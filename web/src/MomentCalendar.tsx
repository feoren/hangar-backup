import {
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";

import type { ErrorCode, Run } from "./api";
import { clock, dayName, dayStart, moment } from "./days";
import { FileIcon } from "./FileIcon";
import { count } from "./format";
import { Icon } from "./Icon";
import {
  dayState,
  olderMoments,
  plusDays,
  plusMonths,
  runsByDay,
  weekdayOf,
  weeksOf,
  type Moments,
} from "./moments";
import { shownState, StateIcon, StateMark } from "./RunParts";
import { language, text } from "./text";
import { Dialog, ErrorText } from "./ui";

interface MomentPickProps {
  run: Run;
  moments: Moments;
  /** Shows the same place in another backup. */
  go: (id: number) => void;
  nowMs: number;
  /** Ways to go that stand below. */
  children?: ReactNode;
}

/** The backup that is open, with the ones before and after it and a calendar with all of them. */
export function MomentPick({ run, moments, go, nowMs, children }: MomentPickProps) {
  const id = useId();
  const [choosing, setChoosing] = useState(false);
  const { runs } = moments;
  const at = runs.findIndex((other) => other.id === run.id);
  const [newer, older] = [runs[at - 1], runs[at + 1]];
  const said = moment(run.startedAt * 1000, nowMs);
  if (runs.length < 2 && moments.before === null) {
    return (
      <p className="moment">
        {text("browse.moment")} {said}
      </p>
    );
  }
  return (
    <div className="moment" role="group" aria-labelledby={id}>
      <span id={id} className="moment-label">
        {text("browse.moment")}
      </span>
      <div className="moment-pick">
        <button
          type="button"
          className="quiet"
          aria-label={text("browse.older")}
          title={text("browse.older")}
          aria-disabled={!older}
          onClick={() => {
            if (older) go(older.id);
          }}
        >
          <FileIcon name="older" />
        </button>
        <button
          type="button"
          className="quiet moment-open"
          aria-haspopup="dialog"
          aria-label={`${said}. ${text("moments.choose")}`}
          title={text("moments.choose")}
          onClick={() => {
            setChoosing(true);
          }}
        >
          <Icon name="calendar" />
          <span>{said}</span>
        </button>
        <button
          type="button"
          className="quiet"
          aria-label={text("browse.newer")}
          title={text("browse.newer")}
          aria-disabled={!newer}
          onClick={() => {
            if (newer) go(newer.id);
          }}
        >
          <FileIcon name="newer" />
        </button>
      </div>
      {children}
      {choosing && (
        <Calendar
          run={run}
          moments={moments}
          nowMs={nowMs}
          go={(other) => {
            setChoosing(false);
            if (other !== run.id) go(other);
          }}
          close={() => {
            setChoosing(false);
          }}
        />
      )}
    </div>
  );
}

const monthName = new Intl.DateTimeFormat(language, { month: "long", year: "numeric" });
const dayLabel = new Intl.DateTimeFormat(language, { dateStyle: "full" });
// A week that begins on a Monday.
const WEEK = [0, 1, 2, 3, 4, 5, 6].map((day) => new Date(2024, 0, 1 + day));
const shortWeekday = new Intl.DateTimeFormat(language, { weekday: "short" });
const longWeekday = new Intl.DateTimeFormat(language, { weekday: "long" });

const monthStart = (ms: number) => {
  const day = new Date(ms);
  return new Date(day.getFullYear(), day.getMonth(), 1).getTime();
};

interface CalendarProps extends Omit<MomentPickProps, "children"> {
  close: () => void;
}

/** A month at a time, with the keys of the date picker of the ARIA patterns. */
function Calendar({ run, moments, go, nowMs, close }: CalendarProps) {
  const [known, setKnown] = useState(moments);
  const [error, setError] = useState<ErrorCode | null>(null);
  // The day the keys stand on; its month is the one shown.
  const [day, setDay] = useState(() => dayStart(run.startedAt * 1000));
  // The day whose times are listed.
  const [opened, setOpened] = useState(day);
  const focused = useRef<HTMLButtonElement>(null);
  const move = useRef(true);
  const heading = useId();

  const month = monthStart(day);
  const missing = known.before !== null && known.since * 1000 >= month;
  useEffect(() => {
    if (!missing || error) return;
    let current = true;
    void olderMoments(run.jobId, known).then((answer) => {
      if (!current) return;
      if (answer.ok) setKnown(answer.value);
      else setError(answer.error);
    });
    return () => {
      current = false;
    };
  }, [missing, error, run.jobId, known]);

  // The focus goes along where the keys lead, but stays on the arrows of the month.
  useEffect(() => {
    if (move.current) focused.current?.focus();
    move.current = false;
  }, [day]);

  const days = runsByDay(known.runs);
  const today = dayStart(nowMs);
  // Nothing lies before the first backup, as soon as that one is known.
  const first = known.before === null ? dayStart(known.since * 1000) : -Infinity;
  const show = (to: number, focus: boolean) => {
    const within = Math.min(today, Math.max(first, to));
    if (within === day) return;
    move.current = focus;
    setDay(within);
  };
  const press = (event: KeyboardEvent) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const months = event.shiftKey ? 12 : 1;
    const steps: Record<string, () => number> = {
      ArrowLeft: () => plusDays(day, -1),
      ArrowRight: () => plusDays(day, 1),
      ArrowUp: () => plusDays(day, -7),
      ArrowDown: () => plusDays(day, 7),
      Home: () => plusDays(day, -weekdayOf(day)),
      End: () => plusDays(day, 6 - weekdayOf(day)),
      PageUp: () => plusMonths(day, -months),
      PageDown: () => plusMonths(day, months),
    };
    const step = steps[event.key];
    if (!step) return;
    event.preventDefault();
    show(step(), true);
  };
  const choose = (chosen: number) => {
    const runs = days.get(chosen) ?? [];
    show(chosen, true);
    const [only] = runs;
    if (only && runs.length === 1) go(only.id);
    else if (only) setOpened(chosen);
  };
  const weeks = weeksOf(day);
  const empty = !missing && !weeks.flat().some((one) => one !== null && days.has(one));
  const times = monthStart(opened) === month ? (days.get(opened) ?? []) : [];
  return (
    <Dialog title={text("moments.choose")} close={close}>
      <div className="calendar">
        <div className="calendar-month">
          <button
            type="button"
            className="quiet"
            aria-label={text("moments.month.before")}
            title={text("moments.month.before")}
            aria-disabled={month <= first}
            onClick={() => {
              if (month > first) show(plusMonths(day, -1), false);
            }}
          >
            <FileIcon name="older" />
          </button>
          <h3 id={heading} aria-live="polite">
            {monthName.format(month)}
          </h3>
          <button
            type="button"
            className="quiet"
            aria-label={text("moments.month.after")}
            title={text("moments.month.after")}
            aria-disabled={month >= monthStart(today)}
            onClick={() => {
              if (month < monthStart(today)) show(plusMonths(day, 1), false);
            }}
          >
            <FileIcon name="newer" />
          </button>
        </div>
        <table role="grid" aria-labelledby={heading} aria-busy={missing} onKeyDown={press}>
          <thead>
            <tr>
              {WEEK.map((weekday) => (
                <th key={weekday.getDay()} scope="col" abbr={longWeekday.format(weekday)}>
                  {shortWeekday.format(weekday)}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {weeks.map((week, index) => (
              <tr key={index}>
                {week.map((one, weekday) =>
                  one === null ? (
                    <td key={weekday} />
                  ) : (
                    <DayCell
                      key={weekday}
                      ms={one}
                      runs={days.get(one) ?? []}
                      today={one === today}
                      future={one > today}
                      open={one === opened}
                      button={one === day ? focused : undefined}
                      choose={() => {
                        choose(one);
                      }}
                    />
                  ),
                )}
              </tr>
            ))}
          </tbody>
        </table>
        <p role="status" className={missing || empty ? "muted" : "unseen"}>
          {missing && !error ? text("loading") : empty ? text("moments.month.none") : ""}
        </p>
        {error && (
          <div role="alert">
            <ErrorText error={error} />
            <button
              type="button"
              className="quiet"
              onClick={() => {
                setError(null);
              }}
            >
              {text("retry")}
            </button>
          </div>
        )}
        {times.length > 1 && (
          <div className="calendar-times" role="group" aria-label={dayName(opened, nowMs)}>
            <p role="status">
              <strong>{dayName(opened, nowMs)}</strong>
            </p>
            <ul>
              {times.map((other) => (
                <li key={other.id}>
                  <button
                    type="button"
                    className="quiet"
                    aria-current={other.id === run.id || undefined}
                    onClick={() => {
                      go(other.id);
                    }}
                  >
                    {clock(other.startedAt * 1000)}
                    <StateMark state={shownState(other)} />
                  </button>
                </li>
              ))}
            </ul>
          </div>
        )}
        <ul className="calendar-legend">
          <li data-day="complete">
            <StateIcon state="succeeded" size={14} />
            {text("state.succeeded")}
          </li>
          <li data-day="gaps">
            <StateIcon state="warnings" size={14} />
            {text("state.warnings")}
          </li>
          <li>
            <span className="calendar-none" />
            <span className="calendar-word">{text("strip.none")}</span>
          </li>
        </ul>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("close")}
          </button>
        </div>
      </div>
    </Dialog>
  );
}

interface DayCellProps {
  ms: number;
  runs: Run[];
  today: boolean;
  future: boolean;
  open: boolean;
  /** For the one day that Tab leads to. */
  button: RefObject<HTMLButtonElement | null> | undefined;
  choose: () => void;
}

function DayCell({ ms, runs, today, future, open, button, choose }: DayCellProps) {
  const state = runs.length === 0 ? undefined : dayState(runs);
  const sign = state === "complete" ? "succeeded" : "warnings";
  const said = [
    dayLabel.format(ms),
    state === undefined ? text("strip.none") : text(`state.${sign}`),
    runs.length > 1 && text("moments.count", { count: runs.length }),
  ].filter((part) => part !== false);
  return (
    <td role="gridcell" aria-selected={open}>
      <button
        ref={button}
        type="button"
        tabIndex={button ? 0 : -1}
        data-day={state}
        aria-label={said.join(", ")}
        aria-current={today ? "date" : undefined}
        aria-disabled={state === undefined}
        disabled={future}
        onClick={choose}
      >
        <span>{new Date(ms).getDate()}</span>
        {state && <StateIcon state={sign} size={12} />}
        {runs.length > 1 && <i aria-hidden="true">{count(runs.length)}</i>}
      </button>
    </td>
  );
}
