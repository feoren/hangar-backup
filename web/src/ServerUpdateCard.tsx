// Whether there is a newer server, and how it gets here. The server does not replace itself: for that
// it would need the whole machine it runs on.

import { useEffect } from "react";

import { serverNow } from "./calendar";
import { ago } from "./format";
import { Icon } from "./Icon";
import { useRights } from "./rights";
import { Link } from "./router";
import {
  fetchServerNews,
  newsAddress,
  saveServerNews,
  UPDATE_COMMANDS,
  versionLine,
} from "./serverUpdate";
import { cardAddress } from "./settingsCards";
import { text } from "./text";
import { CopyButton, ErrorText, Toggle, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

const REFRESH_MS = 60_000;
const LOOKING_MS = 2_000;
/** The server itself looks once a day. */
const HINT_REFRESH_MS = 60 * 60_000;

export function ServerUpdateCard() {
  const { value, error, reload } = useLoaded(fetchServerNews, REFRESH_MS);
  const { sending, error: failed, send } = useSending();
  // The server says yes before it has looked: until then nothing is known, not even "no news".
  const looking = value?.looks === true && value.checkedAt === null && !value.failed;
  useEffect(() => {
    if (!looking) return;
    const timer = setInterval(() => void reload(), LOOKING_MS);
    return () => {
      clearInterval(timer);
    };
  }, [looking, reload]);
  // A server that does not know it yet: nothing to offer.
  if (error === "not_found") return null;
  return (
    <section className="settings card" aria-labelledby="server-update">
      <h3 id="server-update">
        <Icon name="update" />
        {text("server_update")}
      </h3>
      {!value && <Waiting error={error} retry={reload} />}
      {value && (
        <>
          <Toggle
            label={text("server_update.look")}
            hint={text("server_update.look.hint")}
            checked={value.looks}
            disabled={sending}
            change={(looks) => void send(() => saveServerNews(looks)).then(reload)}
          />
          <div role="status">
            {(sending || looking) && <p className="muted">{text("server_update.looking")}</p>}
            {!sending && !looking && value.looks && value.newer === null && (
              <p className={value.failed ? "notice" : "ok-line"}>
                {text(value.failed ? "server_update.failed" : "server_update.none")}
              </p>
            )}
            {!sending && value.looks && value.checkedAt !== null && (
              <p className="muted">
                {text("server_update.checked", { when: ago(value.checkedAt, serverNow()) })}
              </p>
            )}
          </div>
          {value.newer !== null && (
            <HowToUpdate version={value.newer} shown={value.shown ?? value.newer} />
          )}
        </>
      )}
      <div role="alert">
        <ErrorText error={failed} />
      </div>
    </section>
  );
}

function HowToUpdate({ version, shown }: { version: string; shown: string }) {
  const line = versionLine(version);
  return (
    <div className="update-steps">
      <p>
        <strong>{text("server_update.newer", { version: shown })}</strong>{" "}
        <a href={newsAddress(version)} target="_blank" rel="noopener noreferrer">
          {text("server_update.news")}
        </a>
      </p>
      <p className="notice">{text("server_update.before")}</p>
      <ol className="steps">
        <li>
          <p>{text("server_update.version", { file: ".env", beside: "docker-compose.yml" })}</p>
          <div className="copy-line">
            <pre className="command">{line}</pre>
            <CopyButton value={line} quiet />
          </div>
        </li>
        <li>
          <p>{text("server_update.commands")}</p>
          <div className="copy-line">
            <pre className="command">{UPDATE_COMMANDS}</pre>
            <CopyButton value={UPDATE_COMMANDS} quiet />
          </div>
        </li>
      </ol>
    </div>
  );
}

/** In the menu, only for who can do something about it, and only when there is something. */
export function ServerUpdateHint({ folded }: { folded: boolean }) {
  return useRights().manage ? <Hint folded={folded} /> : null;
}

function Hint({ folded }: { folded: boolean }) {
  const { value } = useLoaded(fetchServerNews, HINT_REFRESH_MS);
  if (!value?.shown) return null;
  const said = text("server_update.hint", { version: value.shown });
  return (
    <Link
      to={cardAddress("server-update")}
      className="button plain update-hint"
      title={folded ? said : undefined}
    >
      <Icon name="update" />
      <span className="label">{said}</span>
    </Link>
  );
}
