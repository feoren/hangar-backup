import { useState, type ReactNode, type SubmitEvent } from "react";

import { logIn, setUp, type Answer, type ErrorCode } from "./api";
import type { MessageKey } from "./i18n";
import { text } from "./text";

/** As the server counts them: characters, not UTF-16 units. */
export const MIN_PASSWORD_CHARS = 10;

type FieldId = "code" | "password" | "repeated";

interface Problem {
  text: MessageKey;
  /** The field to correct, when it is one. */
  field?: FieldId;
}

const FIELD_OF_ERROR: Partial<Record<ErrorCode, FieldId>> = {
  wrong_code: "code",
  wrong_password: "password",
  code: "code",
};

interface FormProps {
  /** Asks the server for the session again. */
  done: () => Promise<void>;
}

export function LoginForm({ done }: FormProps) {
  const [password, setPassword] = useState("");
  // Asked for once the password is right and the server wants the second factor as well.
  const [code, setCode] = useState<string | null>(null);
  if (code !== null) {
    return (
      <Form
        key="code"
        submit="login.submit"
        send={() => logIn(password, code)}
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
            hint="factor.code.hint"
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
    <Form
      key="password"
      submit="login.submit"
      send={() => logIn(password)}
      done={done}
      goOn={(error) => {
        if (error !== "code_needed") return false;
        setCode("");
        return true;
      }}
    >
      {(wrong) => (
        <PasswordField
          id="password"
          wrong={wrong}
          label="password.label"
          value={password}
          change={setPassword}
          autoComplete="current-password"
          autoFocus
        />
      )}
    </Form>
  );
}

export function SetupForm({ done }: FormProps) {
  const [code, setCode] = useState("");
  const [password, setPassword] = useState("");
  const [repeated, setRepeated] = useState("");

  const check = (): Problem | null => {
    if (Array.from(password).length < MIN_PASSWORD_CHARS) {
      return { text: "password.short", field: "password" };
    }
    return password === repeated ? null : { text: "password.differs", field: "repeated" };
  };

  return (
    <Form submit="setup.submit" check={check} send={() => setUp(code, password)} done={done}>
      {(wrong) => (
        <>
          <Field
            id="code"
            wrong={wrong}
            label="setup.code"
            hint="setup.hint"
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
            hint="password.rule"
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
  hint?: MessageKey;
  value: string;
  change: (value: string) => void;
  type?: "text" | "password";
  autoComplete: "off" | "current-password" | "new-password" | "one-time-code";
  autoCapitalize?: "characters" | "off";
  spellCheck?: boolean;
  autoFocus?: boolean;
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
      {hint && <small id={`${id}-hint`}>{text(hint)}</small>}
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
  back?: () => void;
  children: (wrong: FieldId | undefined) => ReactNode;
}

function Form({ submit, check, send, done, goOn, back, children }: SendingFormProps) {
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
    setSending(false);
    if (code && goOn?.(code)) return;
    if (code) {
      const field = FIELD_OF_ERROR[code];
      show(field ? { text: `error.${code}`, field } : { text: `error.${code}` });
    }
    // Somebody else was faster with the setup: the sign-in form is next.
    if (!code || code === "already_set_up") await done();
  };

  return (
    <form onSubmit={(event) => void handle(event)}>
      {children(problem?.field)}
      <p role="alert" id={ERROR_ID}>
        {problem && text(problem.text)}
      </p>
      <button type="submit" disabled={sending}>
        {text(submit)}
      </button>
      {back && (
        <button type="button" className="quiet" onClick={back}>
          {text("back")}
        </button>
      )}
    </form>
  );
}
