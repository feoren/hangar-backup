// Sharing a file or folder of a backup by a link: making one, and the ones that still work.

import { useId, useState, type SubmitEvent } from "react";

import { isLocalHost } from "./address";
import type { Platform } from "./api";
import { FileIcon } from "./FileIcon";
import { bytes, count, dateTime } from "./format";
import { lastName, plain, shownPath } from "./paths";
import { suggestPassword } from "./passwords";
import { QrCode } from "./QrCode";
import {
  endShare,
  fetchShares,
  MAX_SHARE_PASSWORD_CHARS,
  MIN_SHARE_PASSWORD_CHARS,
  shareAddress,
  shareFile,
  type NewShare,
  type Share,
} from "./sharing";
import { text } from "./text";
import {
  Choice,
  Confirm,
  CopyButton,
  Dialog,
  Done,
  ErrorText,
  Toggle,
  useSending,
  Waiting,
} from "./ui";
import { useLoaded } from "./useLoaded";

const PERIODS = [1, 7, 30] as const;

/** The file or folder a link is made to. */
export interface SharedPlace {
  snapshot: number;
  path: string;
  folder?: boolean;
}

interface ShareDialogProps {
  file: SharedPlace;
  platform: Platform;
  close: () => void;
}

export function ShareDialog({ file, platform, close }: ShareDialogProps) {
  const [days, setDays] = useState<(typeof PERIODS)[number]>(7);
  const [once, setOnce] = useState(false);
  /** `null` while the link opens by itself. */
  const [password, setPassword] = useState<string | null>(null);
  const [made, setMade] = useState<NewShare | null>(null);
  const { sending, error, send } = useSending();
  const name = shownPath(lastName(file.path), platform);
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => shareFile(file.snapshot, file.path, { days, once, password }));
    if (answer?.ok) setMade(answer.value);
  };
  if (made) {
    return (
      <Made key="made" name={name} share={made} once={once} password={password} close={close} />
    );
  }
  const isShort = password !== null && Array.from(password).length < MIN_SHARE_PASSWORD_CHARS;
  return (
    <Dialog key="ask" title={text("share.of", { name })} close={close}>
      <form onSubmit={(event) => void submit(event)}>
        <p>{text(file.folder ? "share.text.folder" : "share.text")}</p>
        <fieldset>
          <legend>{text("share.period")}</legend>
          {PERIODS.map((period) => (
            <Choice
              key={period}
              name="period"
              checked={days === period}
              choose={() => {
                setDays(period);
              }}
              label={text("lock.days", { count: period })}
            />
          ))}
        </fieldset>
        <Toggle
          label={text("share.once")}
          hint={text("share.once.hint")}
          checked={once}
          change={setOnce}
        />
        <Toggle
          label={text("share.password")}
          hint={text("share.password.hint")}
          checked={password !== null}
          change={(wanted) => {
            setPassword(wanted ? suggestPassword() : null);
          }}
        />
        {password !== null && <LinkPassword value={password} change={setPassword} />}
        <p className="muted">{text("share.reach")}</p>
        <div role="alert">
          <ErrorText error={error} />
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" disabled={sending || isShort}>
            {text("share.create")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

interface LinkPasswordProps {
  value: string;
  change: (value: string) => void;
}

/** One is there from the start; whoever likes another one types it or has it made. */
function LinkPassword({ value, change }: LinkPasswordProps) {
  const id = useId();
  return (
    <div className="field">
      <label htmlFor={id}>{text("password.label")}</label>
      <div className="inline secret">
        <input
          id={id}
          // To be read out or copied, so it is there to see.
          type="text"
          value={value}
          // Not one of this browser's: it goes to somebody else.
          autoComplete="off"
          autoCapitalize="off"
          spellCheck={false}
          maxLength={MAX_SHARE_PASSWORD_CHARS}
          required
          aria-describedby={`${id}-hint`}
          onChange={(event) => {
            change(event.target.value);
          }}
        />
        <button
          type="button"
          className="quiet"
          onClick={() => {
            change(suggestPassword());
          }}
        >
          {text("share.password.suggest")}
        </button>
      </div>
      <small id={`${id}-hint`}>
        {text("share.password.rule", { count: MIN_SHARE_PASSWORD_CHARS })}
      </small>
    </div>
  );
}

interface MadeProps {
  name: string;
  share: NewShare;
  once: boolean;
  password: string | null;
  close: () => void;
}

/** The link, this one time: the server keeps no copy of it. */
function Made({ name, share, once, password, close }: MadeProps) {
  const address = shareAddress(share.token);
  return (
    <Dialog title={text("share.ready", { name })}>
      <p>
        {text("share.until", { when: dateTime(share.expiresMs) })}
        {once && ` ${text("share.once.hint")}`}
      </p>
      <QrCode value={address} label={text("share.qr")} />
      <pre className="command">{address}</pre>
      {isLocalHost(location.hostname) && <p className="notice">{text("share.local")}</p>}
      <p className="notice">{text("share.copy_now")}</p>
      {password !== null && (
        <div className="made-password">
          <p>{text("share.password.send")}</p>
          <div className="copy-line">
            <pre className="command">{password}</pre>
            <CopyButton value={password} label={text("share.password.copy")} quiet />
          </div>
        </div>
      )}
      <p className="muted">{text("share.reach")}</p>
      <div className="actions">
        <button type="button" className="quiet" onClick={close}>
          {text("close")}
        </button>
        <CopyButton value={address} />
      </div>
    </Dialog>
  );
}

const REFRESH_MS = 30_000;

/** For the settings of the admin: every link that still works, and how to end one. */
export function SharesCard() {
  const { value, error, reload } = useLoaded(fetchShares, REFRESH_MS);
  const [ending, setEnding] = useState<Share | null>(null);
  const [ended, setEnded] = useState(false);
  return (
    <section className="settings card" aria-labelledby="shares">
      <h3 id="shares">
        <FileIcon name="share" />
        {text("shares")}
      </h3>
      <p>{text("shares.text")}</p>
      {!value ? (
        <Waiting error={error} retry={reload} />
      ) : value.length === 0 ? (
        <p className="muted">{text("shares.none")}</p>
      ) : (
        <ul className="shares">
          {value.map((share) => (
            <OpenShare
              key={share.id}
              share={share}
              end={() => {
                setEnded(false);
                setEnding(share);
              }}
            />
          ))}
        </ul>
      )}
      {ended && <Done focused>{text("shares.ended")}</Done>}
      {ending && (
        <Confirm
          title={text("shares.end.title", { name: plain(lastName(ending.path)) })}
          action={text("shares.end")}
          request={async () => {
            const answer = await endShare(ending.id);
            // Over by itself in the meantime: that is what was wanted.
            return !answer.ok && answer.error === "not_found"
              ? { ok: true as const, value: null }
              : answer;
          }}
          done={() => {
            setEnding(null);
            setEnded(true);
            void reload();
          }}
          close={() => {
            setEnding(null);
          }}
        >
          {text("shares.end.text")}
        </Confirm>
      )}
    </section>
  );
}

function OpenShare({ share, end }: { share: Share; end: () => void }) {
  const { path, size, deviceName, jobName, expiresMs, downloads, maxDownloads } = share;
  const kinds = [
    share.folder && text("shares.folder"),
    bytes(size),
    deviceName,
    jobName,
    share.hasPassword && text("shares.password"),
  ].filter((kind) => kind !== false);
  const name = plain(lastName(path));
  const used =
    maxDownloads === null
      ? text("shares.downloads", { count: count(downloads) })
      : text("shares.downloads.of", { count: count(downloads), all: count(maxDownloads) });
  return (
    <li>
      <div>
        <strong title={plain(path)}>{name}</strong>
        <small>{kinds.join(", ")}</small>
        <small>
          {text("share.until", { when: dateTime(expiresMs) })} {used}
        </small>
      </div>
      <button
        type="button"
        className="quiet"
        aria-label={`${text("shares.end")}: ${name}`}
        onClick={end}
      >
        {text("shares.end")}
      </button>
    </li>
  );
}
