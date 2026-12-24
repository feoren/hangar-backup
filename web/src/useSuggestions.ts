import { useEffect, useState } from "react";

import type { Device } from "./api";
import { fetchSuggestions, lookAgain, type Suggestions } from "./suggestions";

interface Known {
  /** `null` while nothing is known, and for good where the device cannot tell. */
  known: Suggestions | null;
  /** The device is being asked. */
  looking: boolean;
}

/** What the device said last, and then what it says now. That it does not answer, or is too old to
 * know, is no error: the folders can be chosen as ever. */
export function useSuggestions({ id, online, canFolders }: Device): Known {
  const [{ known, looking }, setKnown] = useState<Known>({
    known: null,
    looking: canFolders && online,
  });
  useEffect(() => {
    if (!canFolders) return;
    const left = new AbortController();
    const gone = () => left.signal.aborted;
    const ask = async () => {
      const last = await fetchSuggestions(id);
      if (gone()) return;
      if (last.ok) setKnown({ known: last.value, looking: online });
      if (!online) return;
      const now = await lookAgain(id);
      if (gone()) return;
      setKnown((before) => ({ known: now.ok ? now.value : before.known, looking: false }));
    };
    void ask();
    return () => {
      left.abort();
    };
  }, [id, online, canFolders]);
  return { known, looking };
}
