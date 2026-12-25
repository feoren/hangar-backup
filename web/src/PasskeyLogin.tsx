// The button below the sign-in form. It is only there where it works: with a browser that can, and
// a server that has a name passkeys can belong to.

import { useEffect, useState } from "react";

import type { ErrorCode } from "./api";
import { Icon } from "./Icon";
import {
  askForPasskey,
  canPasskeys,
  fetchPasskeyChallenge,
  isFresh,
  isPageOf,
  logInWithPasskey,
  type PasskeyChallenge,
} from "./passkeys";
import { text } from "./text";
import { errorText } from "./ui";

/** Errors that are not about the passkey: the server says these for every sign-in. */
const SAID_AS_IT_IS: ReadonlySet<ErrorCode> = new Set<ErrorCode>([
  "too_many_attempts",
  "busy",
  "unreachable",
  "timeout",
  "internal",
]);

export function PasskeyLogin({ done }: { done: () => Promise<void> }) {
  // Asked for beforehand: a browser lets a page ask for a passkey only right after a click.
  const [challenge, setChallenge] = useState<PasskeyChallenge | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!canPasskeys()) return;
    let current = true;
    void fetchPasskeyChallenge().then((answer) => {
      if (current && answer.ok && isPageOf(answer.value.host)) setChallenge(answer.value);
    });
    return () => {
      current = false;
    };
  }, []);
  if (!challenge) return null;

  const signIn = async (): Promise<string | null> => {
    let now = challenge;
    if (!isFresh(now)) {
      const next = await fetchPasskeyChallenge();
      if (!next.ok) return errorText(next.error, { retryAfter: next.retryAfter });
      now = next.value;
      setChallenge(now);
    }
    const used = await askForPasskey(now);
    // Whoever closed the window of the browser knows that, and may do it again.
    if (!used.ok) return used.why === "cancelled" ? null : text(`passkey.${used.why}`);
    const answer = await logInWithPasskey(used.value);
    if (answer.ok) {
      await done();
      return null;
    }
    // The server took it once, for good or bad.
    setChallenge({ ...now, askedMs: 0 });
    return SAID_AS_IT_IS.has(answer.error)
      ? errorText(answer.error, { retryAfter: answer.retryAfter })
      : text("passkey.refused");
  };
  const press = async () => {
    if (busy) return;
    setBusy(true);
    setProblem(null);
    setProblem(await signIn());
    setBusy(false);
  };
  return (
    <div className="passkey-login">
      <button type="button" className="quiet" disabled={busy} onClick={() => void press()}>
        <Icon name="key" />
        {text("passkey.login")}
      </button>
      {problem !== null && <p role="alert">{problem}</p>}
    </div>
  );
}
