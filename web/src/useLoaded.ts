import { useCallback, useEffect, useRef, useState } from "react";

import type { Answer, ErrorCode } from "./api";

interface Loaded<T> {
  /** The last good answer. It stays while later ones fail. */
  value: T | undefined;
  error: ErrorCode | null;
  /** Asks again now. */
  reload: () => Promise<void>;
}

/** Asks the server at once and then every `everyMs`. `load` must stay the same between renders. */
export function useLoaded<T>(load: () => Promise<Answer<T>>, everyMs: number | null): Loaded<T> {
  const [value, setValue] = useState<T>();
  const [error, setError] = useState<ErrorCode | null>(null);

  // An answer that comes after the one to a later question says nothing new.
  const asked = useRef(0);
  const answered = useRef(0);
  const ask = useCallback(async (): Promise<(() => void) | null> => {
    const own = ++asked.current;
    const answer = await load();
    if (own < answered.current) return null;
    answered.current = own;
    return () => {
      if (answer.ok) setValue(answer.value);
      setError(answer.ok ? null : answer.error);
    };
  }, [load]);

  useEffect(() => {
    let current = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let first = true;
    const look = async () => {
      // Nobody looks at a hidden page.
      if (first || !document.hidden) {
        first = false;
        const take = await ask();
        if (!current) return;
        take?.();
      }
      if (everyMs !== null) timer = setTimeout(() => void look(), everyMs);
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
