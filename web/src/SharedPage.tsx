import { useCallback, useEffect, useRef, useState, type SubmitEvent } from "react";

import { FileIcon } from "./FileIcon";
import { bytes, count, dateTime } from "./format";
import { plain } from "./paths";
import {
  fetchShared,
  MAX_SHARE_PASSWORD_CHARS,
  SHARED_DOWNLOAD,
  useShareToken,
  type SharedFile,
} from "./sharing";
import { text } from "./text";
import { ThemeSwitch } from "./ThemeSwitch";
import { Done, ErrorText, Field, useLostFocus, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

/** What somebody sees who was sent the link to a file or folder: what it is and one button. */
export function SharedPage() {
  const token = useShareToken();
  useEffect(() => {
    document.title = `${text("shared")} | Hangar Backup`;
  }, []);
  return (
    <main className="start shared">
      <img src={`${import.meta.env.BASE_URL}logo.svg`} alt="" width={56} height={56} />
      <h1>{text("shared")}</h1>
      {token === null ? (
        <div className="start-card">
          <p>{text("shared.missing")}</p>
        </div>
      ) : (
        <Shared key={token} token={token} />
      )}
      <ThemeSwitch />
    </main>
  );
}

function Shared({ token }: { token: string }) {
  const load = useCallback(() => fetchShared(token, null), [token]);
  const { value, error, reload } = useLoaded(load, null);
  // Only here, for as long as the page is open.
  const [opened, setOpened] = useState<{ file: SharedFile; password: string } | null>(null);
  if (opened) return <FileCard token={token} {...opened} arrived />;
  if (value) return <FileCard token={token} file={value} password={null} />;
  if (error === "share_password") {
    return (
      <PasswordCard
        token={token}
        open={(file, password) => {
          setOpened({ file, password });
        }}
      />
    );
  }
  return (
    <div className="start-card">
      {error === "share_gone" ? (
        <p role="alert">{text("error.share_gone")}</p>
      ) : (
        <Waiting error={error} retry={reload} />
      )}
    </div>
  );
}

interface PasswordCardProps {
  token: string;
  open: (file: SharedFile, password: string) => void;
}

/** Until the password is right, the server tells nothing about what it is. */
function PasswordCard({ token, open }: PasswordCardProps) {
  const [password, setPassword] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const { sending, error, retryAfter, send } = useSending();
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => fetchShared(token, password));
    if (answer?.ok) open(answer.value, password);
    else if (answer?.error === "share_password") {
      setPassword("");
      input.current?.focus();
    }
  };
  if (error === "share_gone") {
    return (
      <div className="start-card">
        <p role="alert">{text("error.share_gone")}</p>
      </div>
    );
  }
  return (
    <form onSubmit={(event) => void submit(event)}>
      <p>{text("shared.password")}</p>
      <Field
        ref={input}
        label={text("password.label")}
        type="password"
        autoComplete="off"
        value={password}
        change={setPassword}
        maxLength={MAX_SHARE_PASSWORD_CHARS}
        required
        autoFocus
      />
      <div role="alert">
        {/* Once there was a guess, the link is known to need one: this one was wrong. */}
        <ErrorText
          error={error === "share_password" ? "wrong_password" : error}
          retryAfter={retryAfter}
        />
      </div>
      <button type="submit" disabled={sending || password === ""}>
        {text("next")}
      </button>
    </form>
  );
}

interface FileCardProps {
  token: string;
  file: SharedFile;
  /** `null` for a link without one. */
  password: string | null;
  /** It took the place of the question for the password, and with it the focus. */
  arrived?: boolean;
}

function FileCard({ token, file, password, arrived = false }: FileCardProps) {
  const name = useLostFocus<HTMLDivElement>(arrived);
  const { sending, error, retryAfter, send } = useSending();
  const [started, setStarted] = useState(false);
  const asked = useRef(false);
  const submit = async (event: SubmitEvent<HTMLFormElement>) => {
    if (asked.current) {
      // This time it goes to the server, which answers with the file; the page stays.
      asked.current = false;
      return;
    }
    // A browser would leave the page for a refusal, so the server is asked first.
    event.preventDefault();
    const form = event.currentTarget;
    const answer = await send(() => fetchShared(token, password));
    setStarted(answer?.ok === true);
    if (!answer?.ok) return;
    asked.current = true;
    form.requestSubmit();
  };
  const { downloadsLeft: left } = file;
  return (
    <form method="post" action={SHARED_DOWNLOAD} onSubmit={(event) => void submit(event)}>
      <input type="hidden" name="token" value={token} />
      {password !== null && <input type="hidden" name="password" value={password} />}
      <div ref={name} tabIndex={-1} className="shared-file">
        <span className="entry-icon">
          <FileIcon name={file.folder ? "directory" : "file"} size={32} />
        </span>
        <div>
          <strong>{plain(file.name)}</strong>
          <small>
            {file.folder ? text("shared.folder", { size: bytes(file.size) }) : bytes(file.size)}
          </small>
        </div>
      </div>
      <p>
        {text("share.until", { when: dateTime(file.expiresMs) })}
        {left !== null &&
          ` ${left === 1 ? text("shared.once") : text("shared.left", { count: count(left) })}`}
      </p>
      <button type="submit" disabled={sending}>
        <FileIcon name="download" />
        {text("download")}
      </button>
      {started && <Done>{text("shared.started")}</Done>}
      <div role="alert">
        <ErrorText error={error} retryAfter={retryAfter} />
      </div>
    </form>
  );
}
