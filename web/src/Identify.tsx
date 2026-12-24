// Who takes protection away or lets somebody in shows again who they are: with the password, and with
// the code where the second factor is on. A session alone is not enough for that.

import { useEffect, useRef, useState, type ReactNode, type SubmitEvent } from "react";

import type { Answer, ErrorCode, Identity } from "./api";
import { AgainError, useCode, usePasswordAgain } from "./SecondFactor";
import { text } from "./text";
import { Dialog, Field, useSending } from "./ui";

interface PasswordDialogProps {
  title: string;
  /** What happens then. */
  children: ReactNode;
  action: string;
  danger?: boolean;
  request: (identity: Identity) => Promise<Answer<unknown>>;
  done?: () => void;
  close: () => void;
  /** Another text for an error than everywhere else. */
  say?: (error: ErrorCode) => string | null;
}

/** Asks for the password, and for the code once the server wants it. */
export function PasswordDialog(props: PasswordDialogProps) {
  const { title, children, action, danger = false, request, done, close, say } = props;
  const again = usePasswordAgain();
  const { sending, error, retryAfter, send } = useSending();
  const factor = useCode(error);
  const said = factor.error && say?.(factor.error);
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => request({ password: again.password, code: factor.code }));
    if (!answer || factor.asks(answer) || again.refused(answer)) return;
    // The password was right, only the code is missing yet.
    if (!answer.ok && (answer.error === "code" || answer.error === "code_paused")) return;
    again.clear();
    if (answer.ok) done?.();
  };
  return (
    <Dialog title={title} close={close}>
      <form onSubmit={(event) => void submit(event)}>
        <p>{children}</p>
        <Field label={text("password.label")} {...again.input} autoFocus />
        {factor.field}
        <div role="alert">
          {said ? (
            <p className="error">{said}</p>
          ) : (
            <AgainError error={factor.error} retryAfter={retryAfter} />
          )}
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button
            type="submit"
            className={danger ? "danger" : undefined}
            disabled={sending || again.password === ""}
          >
            {action}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

/** What the dialog tells itself. Everything else is about the settings, so their form tells it. */
const OF_THE_DIALOG: ReadonlySet<ErrorCode> = new Set<ErrorCode>([
  "wrong_password",
  "code_needed",
  "code",
  "code_paused",
  "too_many_attempts",
  "unreachable",
  "timeout",
]);

interface Asking {
  request: (identity: Identity) => Promise<Answer<unknown>>;
  cancel: () => void;
}

/**
 * For settings of which only some need the password: `confirming` sends them without it, and only when
 * the server asks for it `question` is a dialog that does. The form behind it keeps what was typed.
 * The answer is `null` for whoever closed the dialog instead.
 */
export function useConfirming() {
  const [asking, setAsking] = useState<Asking | null>(null);
  /** What had the focus before: a button that waits is disabled and loses it. */
  const from = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (asking || !from.current || from.current.matches(":disabled")) return;
    from.current.focus();
    from.current = null;
  });
  const confirming = async <T,>(
    request: (identity?: Identity) => Promise<Answer<T>>,
  ): Promise<Answer<T> | null> => {
    const focused = document.activeElement;
    const first = await request();
    if (first.ok || first.error !== "wrong_password") return first;
    from.current = focused instanceof HTMLElement ? focused : null;
    return new Promise((resolve) => {
      const end = (answer: Answer<T> | null) => {
        setAsking(null);
        resolve(answer);
      };
      setAsking({
        request: async (identity) => {
          const answer = await request(identity);
          if (answer.ok || !OF_THE_DIALOG.has(answer.error)) end(answer);
          return answer;
        },
        cancel: () => {
          end(null);
        },
      });
    });
  };
  const question = asking && (
    <PasswordDialog
      title={text("identify")}
      action={text("factor.confirm")}
      request={asking.request}
      close={asking.cancel}
    >
      {text("identify.text")}
    </PasswordDialog>
  );
  return { confirming, question };
}
