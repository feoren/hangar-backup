// Going back and forth in time with a slider, from the oldest state on the left to the newest.

import { useEffect, useState } from "react";

import type { Run } from "./api";
import { moment } from "./days";
import { date } from "./format";
import { MomentPick } from "./MomentCalendar";
import type { MomentBook, Moments } from "./moments";
import { text } from "./text";

/** How long the slider rests before anything is loaded for the place it stands at. */
const REST_MS = 250;

export interface Stop {
  id: number;
  /** In milliseconds. */
  ms: number;
}

interface TimeSliderProps {
  /** Oldest first. */
  stops: Stop[];
  /** The one that is shown. */
  at: number;
  nowMs: number;
  /** At once, with every step of the slider. */
  pass: (id: number) => void;
  /** Once it rests. */
  rest: (id: number) => void;
}

/** One step for every state, however far apart they are, so each can be reached with the keys. */
export function TimeSlider({ stops, at, nowMs, pass, rest }: TimeSliderProps) {
  const [waiting, setWaiting] = useState<{ id: number; rest: (id: number) => void } | null>(null);
  useEffect(() => {
    // Moved on by another way, whatever the slider still waited for is over.
    if (!waiting || waiting.id !== at) return;
    const timer = setTimeout(() => {
      setWaiting(null);
      waiting.rest(waiting.id);
    }, REST_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [waiting, at]);
  const [oldest, newest] = [stops[0]?.ms ?? 0, stops.at(-1)?.ms ?? 0];
  const place = Math.max(
    0,
    stops.findIndex(({ id }) => id === at),
  );
  return (
    <div className="timeline">
      <input
        type="range"
        aria-label={text("timeline")}
        aria-valuetext={moment(stops[place]?.ms ?? 0, nowMs)}
        min={0}
        max={stops.length - 1}
        step={1}
        value={place}
        onChange={(event) => {
          const to = stops[Number(event.target.value)];
          if (!to) return;
          pass(to.id);
          setWaiting({ id: to.id, rest });
        }}
      />
      <span className="timeline-ends" aria-hidden="true">
        <span>{date(oldest)}</span>
        <span>{date(newest)}</span>
      </span>
    </div>
  );
}

interface MomentBarProps {
  /** The backup the page is about, which may still be loading. */
  open: number;
  /** The one that is shown. */
  run: Run;
  moments: Moments;
  book: MomentBook;
  nowMs: number;
  /** Shows the same place in another backup. With the slider the way there leaves no trace in the
   * history of the browser. */
  go: (id: number, how: "push" | "replace") => void;
}

/** Which backup is looked at, and three ways to another one: arrows, a calendar and a slider. */
export function MomentBar({ open, run, moments, book, nowMs, go }: MomentBarProps) {
  const [all, setAll] = useState<Moments | null>(null);
  const isPart = moments.before !== null;
  const job = run.jobId;
  useEffect(() => {
    if (!isPart) return;
    let current = true;
    void book
      .all(job, () => current)
      .then((known) => {
        if (current) setAll(known);
      });
    return () => {
      current = false;
    };
  }, [isPart, job, book]);
  // The book only ever grows: the one that knows more is the later one.
  const known = all !== null && all.runs.length >= moments.runs.length ? all : moments;
  const { runs } = known;

  // Where the slider is moved to; without that the address says which one is open.
  const [passed, setPassed] = useState<number | null>(null);
  const find = (id: number | null) => runs.find((other) => other.id === id);
  const shown = find(passed) ?? find(open) ?? run;
  return (
    <MomentPick
      run={shown}
      moments={known}
      nowMs={nowMs}
      go={(id) => {
        setPassed(null);
        go(id, "push");
      }}
    >
      {runs.length > 1 && (
        <>
          <TimeSlider
            stops={runs.map(({ id, startedAt }) => ({ id, ms: startedAt * 1000 })).reverse()}
            at={shown.id}
            nowMs={nowMs}
            pass={setPassed}
            rest={(id) => {
              setPassed(null);
              if (id !== open) go(id, "replace");
            }}
          />
          {known.before !== null && all !== null && (
            <small className="muted">{text("timeline.further")}</small>
          )}
        </>
      )}
    </MomentPick>
  );
}
