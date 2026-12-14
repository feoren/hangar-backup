// Parts every page is made of.

import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentProps,
  type ReactNode,
  type SubmitEvent,
} from "react";

import type { Answer, ErrorCode } from "./api";
import { text } from "./text";

/** The heading of a page. Takes the focus, so a screen reader starts here and not at the top. */
export function PageTitle({ title, children }: { title: string; children?: ReactNode }) {
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    heading.current?.focus();
  }, []);
  useEffect(() => {
    document.title = `${title} | Hangar Backup`;
  }, [title]);
  return (
    <header className="page-title">
      <h1 ref={heading} tabIndex={-1}>
        {title}
      </h1>
      {children}
    </header>
  );
}

export function ErrorText({ error }: { error: ErrorCode | null }) {
  return error && <p className="error">{text(`error.${error}`)}</p>;
}

/** For a part that takes the place of another one once it is `ready`. What had the focus may have
 * gone with the old part; then this one takes it, so nobody starts at the top again. */
export function useLostFocus<T extends HTMLElement>(ready: boolean) {
  const part = useRef<T>(null);
  useEffect(() => {
    const focused = document.activeElement;
    const lost = focused === null || focused.matches("body, dialog");
    if (ready && lost) part.current?.focus();
  }, [ready]);
  return part;
}

interface WaitingProps {
  error: ErrorCode | null;
  /** For what does not ask again by itself. */
  retry?: () => Promise<void>;
}

/** What a page shows while it has nothing to show yet. */
export function Waiting({ error, retry }: WaitingProps) {
  const [retrying, setRetrying] = useState(false);
  const again = async () => {
    setRetrying(true);
    await retry?.();
    setRetrying(false);
  };
  return error && !retrying ? (
    <div role="alert">
      <ErrorText error={error} />
      {retry && (
        <button type="button" className="quiet" onClick={() => void again()}>
          {text("retry")}
        </button>
      )}
    </div>
  ) : (
    <p role="status" className="muted">
      {text("loading")}
    </p>
  );
}

/** Runs one request at a time and keeps its error. */
export function useSending() {
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<ErrorCode | null>(null);
  const send = async <T,>(request: () => Promise<Answer<T>>): Promise<Answer<T> | null> => {
    if (sending) return null;
    setSending(true);
    setError(null);
    const answer = await request();
    setSending(false);
    if (!answer.ok) setError(answer.error);
    return answer;
  };
  return { sending, error, send };
}

interface FieldProps extends Omit<ComponentProps<"input">, "onChange" | "value"> {
  label: string;
  hint?: string | undefined;
  value: string;
  change: (value: string) => void;
}

export function Field({ label, hint, change, ...input }: FieldProps) {
  const id = useId();
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <input
        id={id}
        aria-describedby={hint === undefined ? undefined : `${id}-hint`}
        onChange={(event) => {
          change(event.target.value);
        }}
        {...input}
      />
      {hint !== undefined && <small id={`${id}-hint`}>{hint}</small>}
    </div>
  );
}

interface ChoiceProps {
  name: string;
  checked: boolean;
  choose: () => void;
  label: string;
  hint?: string;
  disabled?: boolean;
}

export function Choice({ name, checked, choose, label, hint, disabled }: ChoiceProps) {
  return (
    <label className="choice">
      <input type="radio" name={name} checked={checked} onChange={choose} disabled={disabled} />
      <span>
        {label}
        {hint !== undefined && <small>{hint}</small>}
      </span>
    </label>
  );
}

interface DialogProps {
  title: string;
  close: () => void;
  wide?: boolean;
  children: ReactNode;
}

/** Keeps the focus inside and gives it back, as the browser does for a modal dialog. */
export function Dialog({ title, close, wide, children }: DialogProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  // Before the page changes: closed any later, the browser could not give the focus back.
  useLayoutEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => {
      element?.close();
    };
  }, []);
  return (
    <dialog
      ref={dialog}
      className={wide ? "wide" : undefined}
      aria-labelledby={id}
      onCancel={(event) => {
        // React decides when it goes.
        event.preventDefault();
        close();
      }}
    >
      <h2 id={id}>{title}</h2>
      {children}
    </dialog>
  );
}

interface ConfirmProps {
  title: string;
  /** What is lost. */
  children: ReactNode;
  action: string;
  request: () => Promise<Answer<unknown>>;
  done: () => void;
  close: () => void;
}

/** Asks before something is gone for good. */
export function Confirm({ title, children, action, request, done, close }: ConfirmProps) {
  const { sending, error, send } = useSending();
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(request);
    if (answer?.ok) done();
  };
  return (
    <Dialog title={title} close={close}>
      <form onSubmit={(event) => void submit(event)}>
        <p>{children}</p>
        <div role="alert">
          <ErrorText error={error} />
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" className="danger" disabled={sending}>
            {action}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

export function CopyButton({ value }: { value: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      onClick={() => {
        void navigator.clipboard.writeText(value).then(
          () => {
            setCopied(true);
          },
          () => {
            setCopied(false);
          },
        );
      }}
    >
      {text(copied ? "copied" : "copy")}
    </button>
  );
}
