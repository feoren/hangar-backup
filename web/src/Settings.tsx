import { useState, type ReactNode, type SubmitEvent } from "react";

import { changePassword, fetchRecoveryKey, setRecoveryKeySaved, type SessionInfo } from "./api";
import { Icon } from "./Icon";
import { LockPeriod } from "./LockPeriod";
import { Members } from "./Members";
import { NoticeCard } from "./NoticeCard";
import { useRights } from "./rights";
import { SecondCopy } from "./SecondCopy";
import { SecondFactorCard, useCode } from "./SecondFactor";
import { MIN_PASSWORD_CHARS } from "./SignIn";
import { StoreCheck } from "./StoreCheck";
import { TrialPlan } from "./Trials";
import { text } from "./text";
import { CopyButton, Done, ErrorText, Field, PageTitle, useSending } from "./ui";

interface SettingsProps {
  session: SessionInfo;
  refresh: () => Promise<void>;
}

export function Settings({ session, refresh }: SettingsProps) {
  const { manage } = useRights();
  return (
    <>
      <PageTitle title={text("nav.settings")} />
      {manage && (
        <>
          <Group id="told" title={text("settings.told")} hint={text("settings.told.hint")}>
            <NoticeCard />
          </Group>
          <Group id="safe" title={text("settings.safe")} hint={text("settings.safe.hint")}>
            <RecoveryKey saved={session.recoveryKeySaved} refresh={refresh} />
            <StoreCheck />
            <TrialPlan />
            <SecondCopy />
            <LockPeriod />
          </Group>
          <Group id="people" title={text("settings.people")} hint={text("settings.people.hint")}>
            <Members />
          </Group>
        </>
      )}
      <Group
        id="access"
        title={text("settings.access")}
        hint={
          session.name === null
            ? text("settings.access.hint")
            : text("settings.access.as", { name: session.name })
        }
      >
        <SecondFactorCard />
        <Password />
      </Group>
      {session.serverVersion !== null && (
        <p className="muted">{text("server.version", { version: session.serverVersion })}</p>
      )}
    </>
  );
}

interface GroupProps {
  id: string;
  title: string;
  hint: string;
  children: ReactNode;
}

/** Settings that belong together, with what they are about beside them. */
function Group({ id, title, hint, children }: GroupProps) {
  return (
    <section className="settings-group" aria-labelledby={id}>
      <header>
        <h2 id={id}>{title}</h2>
        <p className="muted">{hint}</p>
      </header>
      <div className="settings-list">{children}</div>
    </section>
  );
}

interface RecoveryKeyProps {
  saved: boolean;
  refresh: () => Promise<void>;
}

function RecoveryKey({ saved, refresh }: RecoveryKeyProps) {
  const [password, setPassword] = useState("");
  const [key, setKey] = useState<string | null>(null);
  // Once it is saved it is rarely needed: the question for the password waits behind a button.
  const [asked, setAsked] = useState(!saved);
  const { sending, error, send } = useSending();
  const factor = useCode(error);
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => fetchRecoveryKey(password, factor.code));
    // Asked for the code, or mistyped it: the password was right and stays.
    if (!answer || factor.asks(answer) || (!answer.ok && answer.error === "code")) return;
    setPassword("");
    if (!answer.ok) return;
    factor.forget();
    setKey(answer.value);
  };
  const confirm = async () => {
    const answer = await send(setRecoveryKeySaved);
    if (!answer?.ok) return;
    setKey(null);
    setAsked(false);
    await refresh();
  };
  return (
    <section className="settings card">
      <h3>
        <Icon name="key" />
        {text("key")}
      </h3>
      <p>{text("key.text")}</p>
      {saved ? (
        <p className="ok-line">{text("key.done")}</p>
      ) : (
        <p className="notice">{text("key.unsaved")}</p>
      )}
      {!asked ? (
        <div className="actions at-start">
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setAsked(true);
            }}
          >
            {text("key.show")}
          </button>
        </div>
      ) : key === null ? (
        <form onSubmit={(event) => void submit(event)}>
          <Field
            label={text("password.label")}
            type="password"
            autoComplete="current-password"
            value={password}
            change={setPassword}
            required
          />
          {factor.field}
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
        <ErrorText error={factor.error} />
      </div>
    </section>
  );
}

function Password() {
  const { manage } = useRights();
  const [old, setOld] = useState("");
  const [password, setPassword] = useState("");
  const [repeated, setRepeated] = useState("");
  const [problem, setProblem] = useState<"password.short" | "password.differs" | null>(null);
  const [changed, setChanged] = useState(false);
  const [open, setOpen] = useState(false);
  const { sending, error, send } = useSending();
  const factor = useCode(error);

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
    const answer = await send(() => changePassword(old, password, factor.code));
    if (factor.asks(answer) || !answer?.ok) return;
    factor.forget();
    setOld("");
    setPassword("");
    setRepeated("");
    setChanged(true);
    setOpen(false);
  };
  return (
    <section className="settings card">
      <h3>
        <Icon name="lock" />
        {text("password.label")}
      </h3>
      {!open && (
        <div className="actions at-start">
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setChanged(false);
              setOpen(true);
            }}
          >
            {text("password.change")}
          </button>
          {changed && <Done>{text("password.changed")}</Done>}
        </div>
      )}
      {open && (
        <>
          <p>{text(manage ? "password.change.text" : "password.change.own")}</p>
          <form onSubmit={(event) => void submit(event)}>
            <Field
              label={text("password.old")}
              type="password"
              autoComplete="current-password"
              value={old}
              change={setOld}
              required
              autoFocus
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
            {factor.field}
            <div role="alert">
              {problem && <p className="error">{text(problem)}</p>}
              <ErrorText error={factor.error} />
            </div>
            <div className="actions">
              <button
                type="button"
                className="quiet"
                onClick={() => {
                  setOpen(false);
                  setProblem(null);
                  factor.forget();
                }}
              >
                {text("cancel")}
              </button>
              <button type="submit" disabled={sending}>
                {text("password.change")}
              </button>
            </div>
          </form>
        </>
      )}
    </section>
  );
}
