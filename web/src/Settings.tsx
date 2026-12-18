import { useState, type SubmitEvent } from "react";

import { changePassword, fetchRecoveryKey, setRecoveryKeySaved, type SessionInfo } from "./api";
import { Icon } from "./Icon";
import { MIN_PASSWORD_CHARS } from "./SignIn";
import { text } from "./text";
import { CopyButton, ErrorText, Field, PageTitle, useSending } from "./ui";

interface SettingsProps {
  session: SessionInfo;
  refresh: () => Promise<void>;
}

export function Settings({ session, refresh }: SettingsProps) {
  return (
    <>
      <PageTitle title={text("nav.settings")} />
      <div className="settings-list">
        <RecoveryKey saved={session.recoveryKeySaved} refresh={refresh} />
        <Password />
      </div>
      {session.serverVersion !== null && (
        <p className="muted">{text("server.version", { version: session.serverVersion })}</p>
      )}
    </>
  );
}

interface RecoveryKeyProps {
  saved: boolean;
  refresh: () => Promise<void>;
}

function RecoveryKey({ saved, refresh }: RecoveryKeyProps) {
  const [password, setPassword] = useState("");
  const [key, setKey] = useState<string | null>(null);
  const { sending, error, send } = useSending();
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => fetchRecoveryKey(password));
    setPassword("");
    if (answer?.ok) setKey(answer.value);
  };
  const confirm = async () => {
    const answer = await send(setRecoveryKeySaved);
    if (!answer?.ok) return;
    setKey(null);
    await refresh();
  };
  return (
    <section className="settings card">
      <h2>
        <Icon name="key" />
        {text("key")}
      </h2>
      <p>{text("key.text")}</p>
      {saved ? (
        <p className="ok-line">{text("key.done")}</p>
      ) : (
        <p className="notice">{text("key.unsaved")}</p>
      )}
      {key === null ? (
        <form onSubmit={(event) => void submit(event)}>
          <Field
            label={text("password.label")}
            type="password"
            autoComplete="current-password"
            value={password}
            change={setPassword}
            required
          />
          <div className="actions">
            <button type="submit" className={saved ? "quiet" : undefined} disabled={sending}>
              {text("key.show")}
            </button>
          </div>
        </form>
      ) : (
        <>
          <pre className="command key-value">{key}</pre>
          <div className="actions">
            <CopyButton value={key} />
            <button type="button" disabled={sending} onClick={() => void confirm()}>
              {text("key.saved")}
            </button>
          </div>
        </>
      )}
      <div role="alert">
        <ErrorText error={error} />
      </div>
    </section>
  );
}

function Password() {
  const [old, setOld] = useState("");
  const [password, setPassword] = useState("");
  const [repeated, setRepeated] = useState("");
  const [problem, setProblem] = useState<"password.short" | "password.differs" | null>(null);
  const [changed, setChanged] = useState(false);
  const { sending, error, send } = useSending();

  const check = () => {
    if (Array.from(password).length < MIN_PASSWORD_CHARS) return "password.short";
    return password === repeated ? null : "password.differs";
  };
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    setChanged(false);
    const found = check();
    setProblem(found);
    if (found) return;
    const answer = await send(() => changePassword(old, password));
    if (!answer?.ok) return;
    setOld("");
    setPassword("");
    setRepeated("");
    setChanged(true);
  };
  return (
    <section className="settings card">
      <h2>{text("password.change")}</h2>
      <p>{text("password.change.text")}</p>
      <form onSubmit={(event) => void submit(event)}>
        <Field
          label={text("password.old")}
          type="password"
          autoComplete="current-password"
          value={old}
          change={setOld}
          required
        />
        <Field
          label={text("password.new")}
          hint={text("password.rule")}
          type="password"
          autoComplete="new-password"
          value={password}
          change={setPassword}
          required
        />
        <Field
          label={text("password.repeat")}
          type="password"
          autoComplete="new-password"
          value={repeated}
          change={setRepeated}
          required
        />
        <div role="alert">
          {problem && <p className="error">{text(problem)}</p>}
          <ErrorText error={error} />
        </div>
        <p role="status">{changed && text("password.changed")}</p>
        <div className="actions">
          <button type="submit" className="quiet" disabled={sending}>
            {text("password.change")}
          </button>
        </div>
      </form>
    </section>
  );
}
