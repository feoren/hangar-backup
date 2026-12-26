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
import { dateTime, inSeconds } from "./format";
import { Icon } from "./Icon";
import { Link } from "./router";
import { text } from "./text";
import type { Crumb } from "./trail";

interface PageTitleProps {
  title: string;
  /** Which part of the thing in the title this page is, where the tabs below show it. */
  part?: string;
  /** The way from the overview to here, without this page. */
  trail?: Crumb[];
  /** What the tab of the browser says before the title, such as how far a backup is. */
  tab?: string | null;
  children?: ReactNode;
}

/** The heading of a page. Takes the focus, so a screen reader starts here and not at the top. */
export function PageTitle({ title, part, trail = [], tab = null, children }: PageTitleProps) {
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    heading.current?.focus();
  }, []);
  // Below a computer the name of the page alone would be the same in every tab.
  const place = trail.length > 1 ? trail.at(-1)?.name : undefined;
  useEffect(() => {
    const names = [tab, part, title, place, "Hangar Backup"];
    document.title = names.filter((name) => name !== null && name !== undefined).join(" | ");
  }, [title, part, tab, place]);
  return (
    <header className="page-title">
      {trail.length > 0 && (
        <nav className="trail" aria-label={text("trail")}>
          <ol>
            {trail.map(({ to, name }) => (
              <li key={to}>
                <Link to={to}>{name}</Link>
              </li>
            ))}
          </ol>
        </nav>
      )}
      <h1 ref={heading} tabIndex={-1}>
        {title}
        {part !== undefined && <span className="unseen">, {part}</span>}
      </h1>
      {children && <div className="page-actions">{children}</div>}
    </header>
  );
}

interface ErrorTextProps {
  error: ErrorCode | null;
  /** From when on the server would do it, when it said so. */
  until?: number | null | undefined;
  /** In how many seconds it may be tried again, when it said so. */
  retryAfter?: number | null | undefined;
}

/** What an error says, with the time where the server named one. */
export function errorText(error: ErrorCode, { until, retryAfter }: Omit<ErrorTextProps, "error">) {
  if (error === "locked" && until) {
    return text("error.locked.until", { when: dateTime(until * 1000) });
  }
  if (error === "code_paused" && retryAfter) {
    return text("error.code_paused.after", { when: inSeconds(retryAfter) });
  }
  return text(`error.${error}`);
}

export function ErrorText({ error, ...times }: ErrorTextProps) {
  return error && <p className="error">{errorText(error, times)}</p>;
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
  // Trying again brings nothing back that is gone.
  if (error === "not_found") {
    return (
      <section className="card empty">
        <p role="alert">{text("error.not_found")}</p>
        <Link to="/" className="button quiet">
          {text("nav.overview")}
        </Link>
      </section>
    );
  }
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

interface DoneProps {
  children: ReactNode;
  /** Takes the focus when it shows up, for whatever had it is gone with what was done. */
  focused?: boolean;
}

/** What just happened, said where it happened and read out to those who do not see it. */
export function Done({ children, focused = false }: DoneProps) {
  const line = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    if (focused) line.current?.focus({ preventScroll: true });
  }, [focused]);
  return (
    <p ref={line} role="status" className="ok-line" tabIndex={focused ? -1 : undefined}>
      {children}
    </p>
  );
}

/** Runs one request at a time and keeps its error. */
export function useSending() {
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<ErrorCode | null>(null);
  /** From when on it would work, when the server says so. */
  const [until, setUntil] = useState<number | null>(null);
  const [retryAfter, setRetryAfter] = useState<number | null>(null);
  /** `null` is no answer: another one was on its way, or whoever was asked something said no. */
  const send = async <T,>(request: () => Promise<Answer<T> | null>): Promise<Answer<T> | null> => {
    if (sending) return null;
    setSending(true);
    setError(null);
    const answer = await request();
    setSending(false);
    if (answer?.ok === false) {
      setError(answer.error);
      setUntil(answer.until ?? null);
      setRetryAfter(answer.retryAfter ?? null);
    }
    return answer;
  };
  return { sending, error, until, retryAfter, send };
}

interface FieldProps extends Omit<ComponentProps<"input">, "onChange" | "value"> {
  label: string;
  hint?: string | undefined;
  /** What is wrong with the value, right below it. */
  problem?: string | undefined;
  value: string;
  change: (value: string) => void;
}

export function Field({ label, hint, problem, change, ...input }: FieldProps) {
  const id = useId();
  const describedBy = [
    problem !== undefined && `${id}-problem`,
    hint !== undefined && `${id}-hint`,
  ].filter(Boolean);
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <input
        id={id}
        aria-invalid={problem !== undefined || undefined}
        aria-describedby={describedBy.join(" ") || undefined}
        onChange={(event) => {
          change(event.target.value);
        }}
        {...input}
      />
      {problem !== undefined && (
        <small id={`${id}-problem`} className="error" role="alert">
          {problem}
        </small>
      )}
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

interface ToggleProps {
  label: ReactNode;
  hint?: ReactNode;
  checked: boolean;
  /** It stands for several, of which only some are on. */
  some?: boolean;
  change: (checked: boolean) => void;
  disabled?: boolean;
}

/** Something that is on or off, in words with a box before them. */
export function Toggle({ label, hint, checked, some = false, change, disabled }: ToggleProps) {
  const box = useRef<HTMLInputElement>(null);
  useEffect(() => {
    // There is no attribute for it, and a click takes it away.
    if (box.current) box.current.indeterminate = some;
  }, [some, checked]);
  return (
    <label className="choice">
      <input
        ref={box}
        type="checkbox"
        checked={checked}
        disabled={disabled}
        onChange={(event) => {
          change(event.target.checked);
        }}
      />
      <span>
        {label}
        {hint !== undefined && <small>{hint}</small>}
      </span>
    </label>
  );
}

interface SegmentsProps<T> {
  /** The name for a screen reader, or the id of the heading that says it. */
  label?: string;
  labelledBy?: string;
  /** Each choice with its name. */
  options: readonly (readonly [value: T, name: ReactNode])[];
  value: T;
  choose: (value: T) => void;
  /** `systems`: all as wide as each other. `fill`: as wide as the form. */
  look?: "systems" | "fill";
  icon?: ReactNode;
}

/** A few ways to see or do the same, beside each other; one of them is on. */
export function Segments<T extends string | number | boolean>(props: SegmentsProps<T>) {
  const { label, labelledBy, options, value, choose, look, icon } = props;
  return (
    <div
      className={look ? `segments ${look}` : "segments"}
      role="group"
      aria-label={label}
      aria-labelledby={labelledBy}
    >
      {icon}
      {options.map(([one, name]) => (
        <button
          key={String(one)}
          type="button"
          aria-pressed={one === value}
          onClick={() => {
            choose(one);
          }}
        >
          {name}
        </button>
      ))}
    </div>
  );
}

interface DialogProps {
  title: string;
  /** Without it only what the dialog holds closes it: for something that is shown just once. */
  close?: () => void;
  wide?: boolean;
  /** As much of the window as there is, to look at something. */
  large?: boolean;
  children: ReactNode;
}

/** Keeps the focus inside and gives it back, as the browser does for a modal dialog. */
export function Dialog({ title, close, wide, large, children }: DialogProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  const id = useId();
  const over = useRef(false);
  // Before the page changes: closed any later, the browser could not give the focus back.
  useLayoutEffect(() => {
    const element = dialog.current;
    over.current = false;
    element?.showModal();
    return () => {
      over.current = true;
      element?.close();
    };
  }, []);
  return (
    <dialog
      ref={dialog}
      className={large ? "large" : wide ? "wide" : undefined}
      aria-labelledby={id}
      onCancel={(event) => {
        // React decides when it goes.
        event.preventDefault();
        close?.();
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape" && !close) event.preventDefault();
      }}
      onClose={(event) => {
        // A browser lets nobody hold a dialog open for good; what is shown once comes back.
        if (!close && !over.current) event.currentTarget.showModal();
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
  /** Nothing is lost: an ordinary question. */
  harmless?: boolean;
  request: () => Promise<Answer<unknown> | null>;
  done: () => void;
  close: () => void;
  /** What to do where the lock period forbids it. */
  whenLocked?: ReactNode;
}

/** Asks before something is gone for good, or before it changes more than it seems. */
export function Confirm({
  title,
  children,
  action,
  harmless = false,
  request,
  done,
  close,
  whenLocked,
}: ConfirmProps) {
  const { sending, error, until, send } = useSending();
  const locked = error === "locked";
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(request);
    if (answer?.ok) done();
  };
  return (
    <Dialog title={title} close={close}>
      <form onSubmit={(event) => void submit(event)}>
        <p>{children}</p>
        <div className="refusal" role="alert">
          <ErrorText error={error} until={until} />
          {locked && whenLocked}
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button
            type="submit"
            className={harmless ? undefined : "danger"}
            disabled={sending || locked}
          >
            {action}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

interface CopyButtonProps {
  value: string;
  /** Beside the main action of its dialog. */
  quiet?: boolean;
  /** What it says instead of only "Copy", where there is more than one to copy. */
  label?: string;
}

export function CopyButton({ value, quiet = false, label }: CopyButtonProps) {
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      className={quiet ? "quiet" : undefined}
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
      {copied ? text("copied") : (label ?? text("copy"))}
    </button>
  );
}

interface MoreMenuProps {
  label: string;
  /** What the button shows instead of the three dots. */
  face?: ReactNode;
  children: ReactNode;
}

/** A few more things to do, folded behind a button with three dots. Choosing one folds it. */
export function MoreMenu({ label, face, children }: MoreMenuProps) {
  const menu = useRef<HTMLDetailsElement>(null);
  const [open, setOpen] = useState(false);
  // A click anywhere else folds it again, as any menu does.
  useEffect(() => {
    if (!open) return;
    const outside = (event: PointerEvent) => {
      if (event.target instanceof Node && !menu.current?.contains(event.target)) setOpen(false);
    };
    document.addEventListener("pointerdown", outside);
    return () => {
      document.removeEventListener("pointerdown", outside);
    };
  }, [open]);
  const fold = () => {
    setOpen(false);
    menu.current?.querySelector("summary")?.focus();
  };
  return (
    <details
      ref={menu}
      className={face ? "more-menu with-face" : "more-menu"}
      open={open}
      onToggle={(event) => {
        setOpen(event.currentTarget.open);
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape" && open) {
          event.preventDefault();
          fold();
        }
      }}
    >
      <summary aria-label={label} title={label}>
        {face ?? <Icon name="more" />}
      </summary>
      <div className="more-items" onClick={fold}>
        {children}
      </div>
    </details>
  );
}
