import { useCallback, useEffect, useRef, useState } from "react";

import type { Answer, ErrorCode } from "./api";

interface Loaded<T> {
  /** The last good answer. It stays while later ones fail. */
  value: T | undefined;
  error: ErrorCode | null;
  /** Asks again now. */
  reload: () => Promise<void>;
}

/** How often a hidden page asks, where something goes on that its tab tells. */
const HIDDEN_MS = 15_000;

/** Asks the server at once and then every `everyMs`. `load` must stay the same between renders, and
 * so must `goesOn`: whether something is on its way that also a hidden page follows, as the title of
 * its tab says how far it is. */
export function useLoaded<T>(
  load: () => Promise<Answer<T>>,
  everyMs: number | null,
  goesOn?: (value: T) => boolean,
): Loaded<T> {
  const [value, setValue] = useState<T>();
  const [error, setError] = useState<ErrorCode | null>(null);

  // An answer that comes after the one to a later question says nothing new.
  const asked = useRef(0);
  const answered = useRef(0);
  const follows = useRef(false);
  const ask = useCallback(async (): Promise<(() => void) | null> => {
    const own = ++asked.current;
    const answer = await load();
    if (own < answered.current) return null;
    answered.current = own;
    if (answer.ok) follows.current = goesOn?.(answer.value) === true;
    return () => {
      if (answer.ok) setValue(answer.value);
      setError(answer.ok ? null : answer.error);
    };
  }, [load, goesOn]);

  useEffect(() => {
    let current = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let first = true;
    const look = async () => {
      // Nobody looks at a hidden page.
      if (first || !document.hidden || follows.current) {
        first = false;
        const take = await ask();
        if (!current) return;
        take?.();
      }
      if (everyMs === null) return;
      const slowly = document.hidden && follows.current;
      timer = setTimeout(() => void look(), slowly ? Math.max(everyMs, HIDDEN_MS) : everyMs);
    };
    void look();
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [ask, everyMs]);

  const reload = useCallback(async () => {
    (await ask())?.();
  }, [ask]);

  return { value, error, reload };
}
