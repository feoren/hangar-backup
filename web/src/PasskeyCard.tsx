// The card in the settings: the passkeys of whoever is signed in, a new one, and taking one away.

import { useEffect, useState, type SubmitEvent } from "react";

import type { Answer, Identity } from "./api";
import { serverNow } from "./calendar";
import { ago, count, date } from "./format";
import { Icon } from "./Icon";
import { PasswordDialog, useConfirming } from "./Identify";
import {
  beginPasskey,
  canPasskeys,
  createPasskey,
  deviceName,
  fetchPasskeys,
  isPageOf,
  MAX_PASSKEY_NAME_CHARS,
  MAX_PASSKEYS,
  PASSKEYS_CHANGED,
  removePasskey,
  savePasskey,
  type Passkey,
  type PasskeyCreation,
  type Refusal,
} from "./passkeys";
import { text } from "./text";
import { Confirm, Dialog, Done, ErrorText, Field, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

const REFRESH_MS = 30_000;

/** Why no passkey can be made here, or `null`. */
function whyNot(host: string | null): string | null {
  if (host === null) return text("passkeys.no_host");
  if (!isPageOf(host)) return text("passkeys.other_host", { host });
  return canPasskeys() ? null : text("passkeys.no_browser");
}

export function PasskeyCard() {
  const { value, error, reload } = useLoaded(fetchPasskeys, REFRESH_MS);
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<Passkey | null>(null);
  const [said, setSaid] = useState<string | null>(null);
  const { confirming, question } = useConfirming();
  useEffect(() => {
    const changed = () => void reload();
    window.addEventListener(PASSKEYS_CHANGED, changed);
    return () => {
      window.removeEventListener(PASSKEYS_CHANGED, changed);
    };
  }, [reload]);
  // A server that does not know them yet: nothing to offer.
  if (error === "not_found") return null;
  const wrong = value ? whyNot(value.host) : null;
  const full = value !== undefined && value.keys.length >= MAX_PASSKEYS;
  return (
    <section className="settings card" aria-labelledby="passkeys">
      <h3 id="passkeys">
        <Icon name="key" />
        {text("passkeys")}
      </h3>
      <p>{text("passkeys.text")}</p>
      {!value && <Waiting error={error} retry={reload} />}
      {value && value.keys.length > 0 && (
        <ul className="shares">
          {value.keys.map((key) => (
            <OnePasskey
              key={key.id}
              passkey={key}
              remove={() => {
                setSaid(null);
                setRemoving(key);
              }}
            />
          ))}
        </ul>
      )}
      {said !== null && <Done focused>{said}</Done>}
      {wrong !== null && <p className="muted">{wrong}</p>}
      {value && wrong === null && full && (
        <p className="muted">{text("passkeys.full", { count: count(MAX_PASSKEYS) })}</p>
      )}
      {value && wrong === null && !full && (
        <div className="actions at-start">
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setSaid(null);
              setAdding(true);
            }}
          >
            <Icon name="plus" />
            {text("passkeys.add")}
          </button>
        </div>
      )}
      {adding && (
        <AddPasskey
          close={() => {
            setAdding(false);
          }}
          done={(name) => {
            setAdding(false);
            setSaid(text("passkeys.added", { name }));
            void reload();
          }}
        />
      )}
      {removing && (
        <Confirm
          title={text("passkeys.remove.title", { name: removing.name })}
          action={text("remove")}
          request={async () => {
            const answer = await confirming((identity) => removePasskey(removing.id, identity));
            // Gone already in another tab: that is what was wanted.
            return answer?.ok === false && answer.error === "not_found"
              ? { ok: true as const, value: null }
              : answer;
          }}
          done={() => {
            setSaid(text("passkeys.removed", { name: removing.name }));
            setRemoving(null);
            void reload();
          }}
          close={() => {
            setRemoving(null);
          }}
        >
          {text("passkeys.remove.text")}
        </Confirm>
      )}
      {question}
    </section>
  );
}

function OnePasskey({ passkey, remove }: { passkey: Passkey; remove: () => void }) {
  const { name, createdAt, lastUsedAt } = passkey;
  return (
    <li>
      <div>
        <strong>{name}</strong>
        <small>
          {text("passkeys.since", { when: date(createdAt * 1000) })}{" "}
          {lastUsedAt === null
            ? text("passkeys.unused")
            : text("passkeys.used", { when: ago(lastUsedAt, serverNow()) })}
        </small>
      </div>
      <button
        type="button"
        className="quiet"
        aria-label={`${text("remove")}: ${name}`}
        onClick={remove}
      >
        {text("remove")}
      </button>
    </li>
  );
}

interface AddPasskeyProps {
  close: () => void;
  done: (name: string) => void;
}

/** First the password, then a name and the device itself. */
function AddPasskey({ close, done }: AddPasskeyProps) {
  const [creation, setCreation] = useState<PasskeyCreation | null>(null);
  if (creation) return <NamePasskey creation={creation} close={close} done={done} />;
  const request = async (identity: Identity): Promise<Answer<unknown>> => {
    const answer = await beginPasskey(identity);
    if (answer.ok) setCreation(answer.value);
    return answer;
  };
  return (
    <PasswordDialog
      title={text("passkeys.add")}
      action={text("next")}
      request={request}
      close={close}
    >
      {text("passkeys.begin")}
    </PasswordDialog>
  );
}

function NamePasskey({ creation, close, done }: AddPasskeyProps & { creation: PasskeyCreation }) {
  const [name, setName] = useState(() => deviceName(navigator.userAgent));
  const [refusal, setRefusal] = useState<Refusal | null>(null);
  const [asking, setAsking] = useState(false);
  const { sending, error, retryAfter, send } = useSending();
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    if (asking) return;
    setRefusal(null);
    setAsking(true);
    const made = await createPasskey(creation);
    setAsking(false);
    if (!made.ok) {
      setRefusal(made.why);
      return;
    }
    const wanted = name.trim();
    const answer = await send(() => savePasskey(wanted, made.value));
    if (answer?.ok) done(wanted);
  };
  // The server took the challenge with the answer: it starts again from the password.
  const over = error !== null;
  return (
    <Dialog title={text("passkeys.add")} close={close}>
      <form onSubmit={(event) => void submit(event)}>
        <p>{text("passkeys.create.text")}</p>
        <Field
          label={text("name")}
          hint={text("passkeys.name.hint")}
          value={name}
          change={setName}
          maxLength={MAX_PASSKEY_NAME_CHARS}
          required
          autoFocus
        />
        <div role="alert">
          {/* Whoever closed the window of the browser knows that. */}
          {refusal !== null && refusal !== "cancelled" && (
            <p className="error">{text(`passkey.${refusal}`)}</p>
          )}
          <ErrorText error={error} retryAfter={retryAfter} />
          {over && <p>{text("passkeys.again")}</p>}
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text(over ? "close" : "cancel")}
          </button>
          {!over && (
            <button type="submit" disabled={asking || sending || name.trim() === ""}>
              {text(asking ? "passkeys.waits" : "passkeys.create")}
            </button>
          )}
        </div>
      </form>
    </Dialog>
  );
}
