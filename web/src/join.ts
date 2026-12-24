// The code of an invite comes in the address, behind the `#`, which is sent to no server. It is
// taken out of the address bar at once and lives only here, until it is used or put aside.

import { useSyncExternalStore } from "react";

const JOIN = /^#join=(.*)$/;

let code: string | null = null;
const listeners = new Set<() => void>();

function decoded(found: string): string {
  try {
    return decodeURIComponent(found);
  } catch {
    // Not one of ours: the server refuses it like any other wrong one.
    return found;
  }
}

function take() {
  const found = JOIN.exec(location.hash)?.[1];
  if (found === undefined) return;
  // Not back in the history either: the address with the code is replaced.
  history.replaceState(null, "", location.pathname + location.search);
  code = decoded(found);
  for (const changed of listeners) changed();
}

take();

function subscribe(changed: () => void) {
  listeners.add(changed);
  window.addEventListener("hashchange", take);
  take();
  return () => {
    listeners.delete(changed);
    window.removeEventListener("hashchange", take);
  };
}

/** The code somebody came with, or `null`. */
export const useJoinCode = () => useSyncExternalStore(subscribe, () => code);

export function forgetJoinCode() {
  code = null;
  for (const changed of listeners) changed();
}

/** The link that `useJoinCode` reads. */
export const joinAddress = (invite: string) =>
  `${new URL(import.meta.env.BASE_URL, location.href).href}#join=${encodeURIComponent(invite)}`;
