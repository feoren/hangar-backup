// The search through all backups of one device or of several, one device after the other.

import { useEffect, useState } from "react";

import type { ErrorCode } from "./api";
import { searchDevice, type DeviceSearch } from "./ease";

export interface Searched extends DeviceSearch {
  device: number;
  /** `open` is asked or will be, `full` rests because it has found a lot already. */
  state: "open" | "full" | "failed" | "over";
  error: ErrorCode | null;
  /** It rests once it has found this many. */
  rest: number;
}

const begin = (device: number, rest: number): Searched => ({
  device,
  found: [],
  next: null,
  searched: 0,
  total: 0,
  incomplete: false,
  state: "open",
  error: null,
  rest,
});

/** What would go wrong at every other device just the same. */
const EVERYWHERE: ErrorCode[] = ["unreachable", "query"];

function added(before: Searched, part: DeviceSearch): Searched {
  const known = new Set(before.found.map(({ path }) => path));
  const found = [...before.found, ...part.found.filter(({ path }) => !known.has(path))];
  const state = part.next === null ? "over" : found.length >= before.rest ? "full" : "open";
  const incomplete = before.incomplete || part.incomplete;
  return { ...before, ...part, found, incomplete, state };
}

/** Asks for one part after the other until all is searched or somebody stops it. A device rests
 * after `most` files: whoever typed one letter gets no endless list. For another query or other
 * devices the part that uses it needs a new `key`. */
export function useSearches(devices: number[], query: string, most: number) {
  const [parts, setParts] = useState(() => devices.map((device) => begin(device, most)));
  const [halted, setHalted] = useState(false);
  const now = halted ? undefined : parts.find(({ state }) => state === "open");
  const running = now !== undefined;
  const device = now?.device;
  const next = now?.next ?? null;
  // Every answer changes it, so the next question goes out also where `next` stays the same.
  const searched = now?.searched;
  useEffect(() => {
    if (device === undefined) return;
    let current = true;
    void searchDevice(device, query, next).then((answer) => {
      if (!current) return;
      if (!answer.ok && EVERYWHERE.includes(answer.error)) setHalted(true);
      setParts((before) =>
        before.map((part) => {
          if (part.device !== device) return part;
          return answer.ok
            ? added(part, answer.value)
            : { ...part, state: "failed", error: answer.error };
        }),
      );
    });
    return () => {
      current = false;
    };
  }, [device, query, next, searched]);
  return {
    parts,
    running,
    /** The device that is searched right now. */
    now: device,
    stop: () => {
      setHalted(true);
    },
    /** Goes on where something is left, or only at one device that rests. */
    goOn: (only?: number) => {
      setHalted(false);
      setParts((before) =>
        before.map((part) =>
          part.state === "over" || (only !== undefined && only !== part.device)
            ? part
            : { ...part, state: "open", error: null, rest: part.found.length + most },
        ),
      );
    },
  };
}
