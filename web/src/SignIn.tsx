import { useState, type ReactNode, type SubmitEvent } from "react";

import { logIn, setUp, type Answer, type ErrorCode } from "./api";
import type { MessageKey } from "./i18n";
import { join } from "./people";
import { PasskeyLogin } from "./PasskeyLogin";
import { text } from "./text";
import { errorText } from "./ui";

/** As the server counts them: characters, not UTF-16 units. */
export const MIN_PASSWORD_CHARS = 10;

type FieldId = "name" | "code" | "password" | "repeated";

interface Problem {
  text: string;
  /** The field to correct, when it is one. */
  field?: FieldId;
}

const FIELD_OF_ERROR: Partial<Record<ErrorCode, FieldId>> = {
  wrong_code: "code",
  wrong_password: "password",
  code: "code",
  code_paused: "code",
  password_length: "password",
  password_common: "password",
};

interface FormProps {
  /** Asks the server for the session again. */
  done: () => Promise<void>;
}

interface LoginFormProps extends FormProps {
  /** Whether there is anybody but the admin; until then nobody needs a name. */
  hasMembers: boolean;
}

export function LoginForm({ done, hasMembers }: LoginFormProps) {
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  // Asked for once the password is right and the server wants the second factor as well.
  const [code, setCode] = useState<string | null>(null);
  if (code !== null) {
    return (
      <Form
        key="code"
        submit="login.submit"
        send={() => logIn(name, password, code)}
        done={done}
        back={() => {
          setCode(null);
          setPassword("");
        }}
      >
        {(wrong) => (
          <Field
            id="code"
            wrong={wrong}
            label="factor.code"
            hint={text("factor.code.hint")}
            value={code}
            change={setCode}
            autoComplete="one-time-code"
            autoCapitalize="off"
            spellCheck={false}
            autoFocus
          />
        )}
      </Form>
    );
  }
  return (
    <>
      <Form
        key="password"
        submit="login.submit"
        send={() => logIn(name, password)}
        done={done}
        goOn={(error) => {
          if (error !== "code_needed") return false;
          setCode("");
          return true;
        }}
        // The server does not say which of the two it was, and neither does this.
        say={hasMembers ? { wrong_password: "login.wrong" } : undefined}
      >
        {(wrong) => (
          <>
            {hasMembers && (
              <Field
                id="name"
                wrong={wrong}
                label="name"
                hint={text("login.name.hint")}
                value={name}
                change={setName}
                autoComplete="username"
                autoCapitalize="off"
                spellCheck={false}
                autoFocus
                required={false}
              />
            )}
            <PasswordField
              id="password"
              wrong={wrong}
              label="password.label"
              value={password}
              change={setPassword}
              autoComplete="current-password"
              autoFocus={!hasMembers}
            />
            <p className="muted">{text("login.tab")}</p>
          </>
        )}
      </Form>
      <PasskeyLogin done={done} />
    </>
  );
}

/** What is wrong with a new password that was typed twice. */
const newPasswordProblem = (password: string, repeated: string): Problem | null => {
  if (Array.from(password).length < MIN_PASSWORD_CHARS) {
    return { text: text("password.short"), field: "password" };
  }
  return password === repeated ? null : { text: text("password.differs"), field: "repeated" };
};

interface JoinFormProps extends FormProps {
  code: string;
  /** Whether somebody is signed in already in this browser. */
  signedIn: boolean;
  /** Puts the invite aside and shows what would be there without it. */
  leave: () => void;
}

/** Whoever was invited sets their own password; the code stands nowhere on the page. */
export function JoinForm({ code, signedIn, leave, done }: JoinFormProps) {
  const [password, setPassword] = useState("");
  const [repeated, setRepeated] = useState("");
  const [over, setOver] = useState(false);
  const away = text(signedIn ? "join.leave" : "join.sign_in");
  if (over) {
    return (
      <section className="start-card">
        <h2>{text("join.over")}</h2>
        <p role="alert">{text("join.over.text")}</p>
        <button type="button" onClick={leave}>
          {away}
        </button>
      </section>
    );
  }
  return (
    <Form
      submit="join.submit"
      check={() => newPasswordProblem(password, repeated)}
      send={() => join(code, password)}
      done={done}
      goOn={(error) => {
        if (error !== "invite") return false;
        setOver(true);
        return true;
      }}
      back={leave}
      backLabel={away}
    >
      {(wrong) => (
        <>
          <h2>{text("join.title")}</h2>
          <p className="muted">{text("join.text")}</p>
          {signedIn && <p className="notice">{text("join.signed_in")}</p>}
          <PasswordField
            id="password"
            wrong={wrong}
            label="password.new"
            hint={text("password.rule", { count: MIN_PASSWORD_CHARS })}
            value={password}
            change={setPassword}
            autoComplete="new-password"
            autoFocus
          />
          <PasswordField
            id="repeated"
            wrong={wrong}
            label="password.repeat"
            value={repeated}
            change={setRepeated}
            autoComplete="new-password"
          />
        </>
      )}
    </Form>
  );
}

export function SetupForm({ done }: FormProps) {
  const [code, setCode] = useState("");
  const [password, setPassword] = useState("");
  const [repeated, setRepeated] = useState("");

  return (
    <Form
      submit="setup.submit"
      check={() => newPasswordProblem(password, repeated)}
      send={() => setUp(code, password)}
      done={done}
    >
      {(wrong) => (
        <>
          <Field
            id="code"
            wrong={wrong}
            label="setup.code"
            hint={text("setup.hint")}
            value={code}
            change={setCode}
            autoComplete="off"
            autoCapitalize="characters"
            spellCheck={false}
            autoFocus
          />
          <PasswordField
            id="password"
            wrong={wrong}
            label="password.new"
            hint={text("password.rule", { count: MIN_PASSWORD_CHARS })}
            value={password}
            change={setPassword}
            autoComplete="new-password"
          />
          <PasswordField
            id="repeated"
            wrong={wrong}
            label="password.repeat"
            value={repeated}
            change={setRepeated}
            autoComplete="new-password"
          />
        </>
      )}
    </Form>
  );
}

interface FieldProps {
  id: FieldId;
  /** The field the last attempt failed at. */
  wrong: FieldId | undefined;
  label: MessageKey;
  hint?: string;
  value: string;
  change: (value: string) => void;
  type?: "text" | "password";
  autoComplete: "off" | "username" | "current-password" | "new-password" | "one-time-code";
  autoCapitalize?: "characters" | "off";
  spellCheck?: boolean;
  autoFocus?: boolean;
  required?: boolean;
}

const PasswordField = (props: FieldProps) => <Field type="password" {...props} />;

function Field({ id, wrong, label, hint, change, ...input }: FieldProps) {
  const isWrong = wrong === id;
  const describedBy = [isWrong && ERROR_ID, hint && `${id}-hint`].filter(Boolean).join(" ");
  return (
    <div className="field">
      <label htmlFor={id}>{text(label)}</label>
      <input
        id={id}
        onChange={(event) => {
          change(event.target.value);
        }}
        aria-invalid={isWrong}
        aria-describedby={describedBy || undefined}
        required
        {...input}
      />
      {hint && <small id={`${id}-hint`}>{hint}</small>}
    </div>
  );
}

const ERROR_ID = "form-error";

interface SendingFormProps extends FormProps {
  submit: MessageKey;
  check?: () => Problem | null;
  send: () => Promise<Answer<null>>;
  /** Whether an error only means that there is a next step. */
  goOn?: (error: ErrorCode) => boolean;
  /** Another text for an error than everywhere else. */
  say?: Partial<Record<ErrorCode, MessageKey>> | undefined;
  back?: () => void;
  backLabel?: string;
  children: (wrong: FieldId | undefined) => ReactNode;
}

function Form(props: SendingFormProps) {
  const { submit, check, send, done, goOn, say, back, backLabel = text("back"), children } = props;
  const [problem, setProblem] = useState<Problem | null>(null);
  const [sending, setSending] = useState(false);

  const show = (found: Problem | null) => {
    setProblem(found);
    if (found?.field) document.getElementById(found.field)?.focus();
  };

  const handle = async (event: SubmitEvent) => {
    event.preventDefault();
    if (sending) return;
    const found = check?.() ?? null;
    show(found);
    if (found) return;
    setSending(true);
    const answer = await send();
    const code = answer.ok ? null : answer.error;
    const retryAfter = answer.ok ? undefined : answer.retryAfter;
    setSending(false);
    if (code && goOn?.(code)) return;
    if (code) {
      const field = FIELD_OF_ERROR[code];
      const own = say?.[code];
      const said = own ? text(own) : errorText(code, { retryAfter });
      show(field ? { text: said, field } : { text: said });
    }
    // Somebody else was faster with the setup: the sign-in form is next.
    if (!code || code === "already_set_up") await done();
  };

  return (
    <form onSubmit={(event) => void handle(event)}>
      {children(problem?.field)}
      <p role="alert" id={ERROR_ID}>
        {problem?.text}
      </p>
      <button type="submit" disabled={sending}>
        {text(submit)}
      </button>
      {back && (
        <button type="button" className="quiet" onClick={back}>
          {backLabel}
        </button>
      )}
    </form>
  );
}
