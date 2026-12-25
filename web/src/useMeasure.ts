import { useCallback, useEffect, useRef, useState } from "react";

import type { Device, ErrorCode } from "./api";
import { askedFor } from "./leaveOut";
import { measure, type Measured } from "./measure";

/** Whoever ticks three folders in a row is asked for once. */
const CALM_MS = 600;

interface Options {
  device: Device;
  paths: string[];
  /** The patterns as typed. */
  excludes: string;
  /** Begins by itself, also with what is chosen from the start. Else only once that changes. */
  eager: boolean;
}

export interface Measuring {
  /** The computer can be asked. */
  can: boolean;
  /** The last answer, also while it is about something older. */
  value: Measured | null;
  /** It is about what is chosen now. */
  fits: boolean;
  running: boolean;
  error: ErrorCode | null;
  ask: () => void;
}

/** How much a job would take. The computer is asked once the folders are chosen or for `ask`, and
 * not for every letter of a pattern; ticking a group needs no question. */
export function useMeasure({ device, paths, excludes, eager }: Options): Measuring {
  const { id, platform } = device;
  const can = device.canMeasure && device.online && !device.detached && paths.length > 0;
  const chosen = JSON.stringify(paths);
  const { excludes: rest, groups } = askedFor(excludes, platform);
  // As text, since it is a new object every time.
  const now = JSON.stringify({ paths, excludes: rest, groups });
  const latest = useRef({ about: now, request: { paths, excludes: rest, groups } });
  const [state, setState] = useState<{
    value: Measured | null;
    about: string | null;
    error: ErrorCode | null;
    asking: string | null;
  }>({ value: null, about: null, error: null, asking: null });
  const own = useRef(0);
  useEffect(() => {
    latest.current = { about: now, request: { paths, excludes: rest, groups } };
  });

  const ask = useCallback(() => {
    const mine = ++own.current;
    const { about, request } = latest.current;
    setState((before) => ({ ...before, error: null, asking: about }));
    void measure(id, request).then((answer) => {
      // Meanwhile somebody asked for something else.
      if (mine !== own.current) return;
      setState((before) =>
        answer.ok
          ? { value: answer.value, about, error: null, asking: null }
          : { ...before, error: answer.error, asking: null },
      );
    });
  }, [id]);
  useEffect(
    () => () => {
      own.current += 1;
    },
    [],
  );

  const begun = useRef(eager ? null : chosen);
  useEffect(() => {
    if (!can || begun.current === chosen) return;
    const timer = setTimeout(() => {
      begun.current = chosen;
      ask();
    }, CALM_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [can, chosen, ask]);

  return {
    can,
    value: state.value,
    fits: state.about === now,
    running: state.asking !== null,
    error: state.error,
    ask,
  };
}
