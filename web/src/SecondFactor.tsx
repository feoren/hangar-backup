import { useRef, useState, type ComponentProps, type ReactNode, type SubmitEvent } from "react";

import type { Answer, ErrorCode } from "./api";
import { count } from "./format";
import { Icon } from "./Icon";
import { QrCode } from "./QrCode";
import { fetchPasskeys, PASSKEYS_CHANGED } from "./passkeys";
import { text } from "./text";
import { CopyButton, Dialog, ErrorText, Field, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";
import {
  beginSecondFactor,
  confirmSecondFactor,
  disableSecondFactor,
  fetchSecondFactor,
  type SecondFactorSecret,
} from "./watch";

/** The codes that are left go down in the sections beside this one, too. */
const REFRESH_MS = 3000;
/** So few left that new ones should be made. */
const FEW_CODES = 3;

export function SecondFactorCard() {
  const { value, error, reload } = useLoaded(fetchSecondFactor, REFRESH_MS);
  const [open, setOpen] = useState<"enable" | "disable" | null>(null);
  // A server that does not know it yet: nothing to offer.
  if (error === "not_found") return null;
  const close = () => {
    setOpen(null);
    void reload();
  };
  return (
    <section className="settings card" aria-labelledby="second-factor">
      <h3 id="second-factor">
        <Icon name="phone" />
        {text("factor")}
      </h3>
      <p>{text("factor.text")}</p>
      {!value && <Waiting error={error} retry={reload} />}
      {value?.enabled === false && (
        <div className="actions at-start">
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setOpen("enable");
            }}
          >
            {text("factor.enable")}
          </button>
        </div>
      )}
      {value?.enabled && (
        <>
          <p className="ok-line">{text("factor.on")}</p>
          <p className={value.recoveryCodesLeft <= FEW_CODES ? "notice" : "muted"}>
            {text("factor.left", { count: count(value.recoveryCodesLeft) })}
            {value.recoveryCodesLeft <= FEW_CODES && ` ${text("factor.few")}`}
          </p>
          <div className="actions at-start">
            <button
              type="button"
              className="quiet danger-text"
              onClick={() => {
                setOpen("disable");
              }}
            >
              {text("switch_off")}
            </button>
          </div>
        </>
      )}
      {open === "enable" && <Enable close={close} />}
      {open === "disable" && <Disable close={close} />}
    </section>
  );
}

interface CodeFieldProps {
  value: string;
  change: (value: string) => void;
  hint?: string;
  /** Only digits come from the app; a recovery code has letters as well. */
  digits?: boolean;
  autoFocus?: boolean;
}

export function CodeField({ value, change, hint, digits, autoFocus = false }: CodeFieldProps) {
  return (
    <Field
      label={text("factor.code")}
      hint={hint}
      value={value}
      change={change}
      inputMode={digits ? "numeric" : "text"}
      autoComplete="one-time-code"
      autoCapitalize="off"
      spellCheck={false}
      maxLength={40}
      required
      autoFocus={autoFocus}
    />
  );
}

/**
 * The password that is asked for again before what a session alone is not enough for. The server
 * refuses it as well when password, second factor or session changed while it was looking, so it is
 * typed anew every time.
 */
export function usePasswordAgain() {
  const [password, setPassword] = useState("");
  const input = useRef<HTMLInputElement>(null);
  return {
    password,
    clear: () => {
      setPassword("");
    },
    /** Takes note of an answer, and says whether it refused the password. */
    refused: (answer: Answer<unknown> | null) => {
      const refused = answer?.ok === false && answer.error === "wrong_password";
      if (refused) {
        setPassword("");
        input.current?.focus();
      }
      return refused;
    },
    /** For its field. */
    input: {
      ref: input,
      type: "password",
      autoComplete: "current-password",
      value: password,
      change: setPassword,
      required: true,
    },
  } as const;
}

/** What went wrong where the password was asked for again. */
export function AgainError({ error, retryAfter }: ComponentProps<typeof ErrorText>) {
  return error === "wrong_password" ? (
    <p className="error">{text("error.wrong_password.again")}</p>
  ) : (
    <ErrorText error={error} retryAfter={retryAfter} />
  );
}

/**
 * The code beside a password that is asked for again. Only the server knows whether it needs one:
 * the field appears with its answer, and what is typed already stays.
 */
export function useCode(error: ErrorCode | null) {
  const [code, setCode] = useState<string | null>(null);
  return {
    code: code ?? undefined,
    /** Takes note of an answer, and says whether it only asks for the code. */
    asks: (answer: Answer<unknown> | null) => {
      const asked = answer?.ok === false && answer.error === "code_needed";
      if (asked) setCode("");
      // Maybe used up, maybe not wanted any more: the next answer asks for it where it is needed.
      if (answer?.ok === false && answer.error === "wrong_password") setCode(null);
      return asked;
    },
    forget: () => {
      setCode(null);
    },
    field: code !== null && (
      <CodeField value={code} change={setCode} hint={text("factor.code.hint")} autoFocus />
    ),
    /** The question for the code is no error: its field says it. */
    error: error === "code_needed" ? null : error,
  };
}

/** Password, then the app, then the recovery codes: three steps in one dialog. */
function Enable({ close }: { close: () => void }) {
  const again = usePasswordAgain();
  const { value: passkeys } = useLoaded(fetchPasskeys, null);
  const [secret, setSecret] = useState<SecondFactorSecret | null>(null);
  const [code, setCode] = useState("");
  const [codes, setCodes] = useState<string[] | null>(null);
  const { sending, error, retryAfter, send } = useSending();
  const begin = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => beginSecondFactor(again.password));
    if (again.refused(answer) || !answer?.ok) return;
    again.clear();
    setSecret(answer.value);
  };
  const confirm = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => confirmSecondFactor(code.replace(/\s/g, "")));
    if (!answer?.ok) return;
    setCodes(answer.value);
    // The server took them all away with it.
    window.dispatchEvent(new Event(PASSKEYS_CHANGED));
  };
  const end = (action: string, wait: boolean): ReactNode => (
    <>
      <div role="alert">
        <AgainError error={error} retryAfter={retryAfter} />
      </div>
      <div className="actions">
        <button type="button" className="quiet" onClick={close}>
          {text("cancel")}
        </button>
        <button type="submit" disabled={sending || wait}>
          {action}
        </button>
      </div>
    </>
  );
  if (codes) {
    return (
      <Dialog key="codes" title={text("factor.codes")}>
        <p>{text("factor.codes.text")}</p>
        <ul className="codes">
          {codes.map((one) => (
            <li key={one}>
              <code>{one}</code>
            </li>
          ))}
        </ul>
        <div className="actions">
          <CopyButton value={codes.join("\n")} quiet />
          <button type="button" onClick={close}>
            {text("factor.codes.saved")}
          </button>
        </div>
      </Dialog>
    );
  }
  if (secret) {
    return (
      <Dialog key="app" title={text("factor")} close={close}>
        <form onSubmit={(event) => void confirm(event)}>
          <p>{text("factor.scan")}</p>
          <QrCode value={secret.uri} label={text("factor.qr")} />
          <CodeField value={code} change={setCode} digits autoFocus />
          <details className="by-path">
            <summary>{text("factor.typed")}</summary>
            <pre className="command">{secret.secret}</pre>
          </details>
          {end(text("factor.confirm"), code.trim() === "")}
        </form>
      </Dialog>
    );
  }
  return (
    <Dialog key="password" title={text("factor")} close={close}>
      <form onSubmit={(event) => void begin(event)}>
        <p>{text("factor.begin")}</p>
        {passkeys && passkeys.keys.length > 0 && (
          <p className="notice">{text("passkeys.factor")}</p>
        )}
        <Field label={text("password.label")} {...again.input} autoFocus />
        {end(text("next"), again.password === "")}
      </form>
    </Dialog>
  );
}

function Disable({ close }: { close: () => void }) {
  const again = usePasswordAgain();
  const [code, setCode] = useState("");
  const { sending, error, retryAfter, send } = useSending();
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => disableSecondFactor(again.password, code.trim()));
    // The code may be used up with it.
    if (again.refused(answer)) setCode("");
    if (answer?.ok) close();
  };
  return (
    <Dialog title={text("factor.disable")} close={close}>
      <form onSubmit={(event) => void submit(event)}>
        <p>{text("factor.disable.text")}</p>
        <Field label={text("password.label")} {...again.input} autoFocus />
        <CodeField value={code} change={setCode} hint={text("factor.code.hint")} />
        <div role="alert">
          <AgainError error={error} retryAfter={retryAfter} />
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" className="danger" disabled={sending}>
            {text("switch_off")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
