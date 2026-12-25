import { useCallback, useEffect, useRef, useState, type SubmitEvent } from "react";

import { FileIcon } from "./FileIcon";
import { bytes, count, dateTime } from "./format";
import { plain } from "./paths";
import { fetchShared, SHARED_DOWNLOAD, useShareToken, type SharedFile } from "./sharing";
import { text } from "./text";
import { ThemeSwitch } from "./ThemeSwitch";
import { Done, ErrorText, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

/** What somebody sees who was sent the link to a file: the file and one button. */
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
  const load = useCallback(() => fetchShared(token), [token]);
  const { value, error, reload } = useLoaded(load, null);
  if (value) return <FileCard token={token} file={value} />;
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

function FileCard({ token, file }: { token: string; file: SharedFile }) {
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
    const answer = await send(() => fetchShared(token));
    setStarted(answer?.ok === true);
    if (!answer?.ok) return;
    asked.current = true;
    form.requestSubmit();
  };
  const { downloadsLeft: left } = file;
  return (
    <form method="post" action={SHARED_DOWNLOAD} onSubmit={(event) => void submit(event)}>
      <input type="hidden" name="token" value={token} />
      <div className="shared-file">
        <span className="entry-icon">
          <FileIcon name="file" size={32} />
        </span>
        <div>
          <strong>{plain(file.name)}</strong>
          <small>{bytes(file.size)}</small>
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
