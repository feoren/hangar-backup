import { useState, type SubmitEvent } from "react";

import { serverNow } from "./calendar";
import { ago, dateTime } from "./format";
import { Icon } from "./Icon";
import { PasswordDialog, useConfirming } from "./Identify";
import { StoreProgress } from "./StoreCheck";
import { text } from "./text";
import { Choice, Confirm, Dialog, ErrorText, Field, useSending, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";
import {
  fetchCopy,
  prepareCopy,
  saveCopy,
  SECRET_KEPT,
  startCopy,
  type BucketTarget,
  type CopySettings,
  type CopyStatus,
} from "./watch";

const REFRESH_MS = 3000;

/** Everything a second time in another place, for when the server's disk breaks or burns. */
export function SecondCopy() {
  const { value, error, reload } = useLoaded(fetchCopy, REFRESH_MS);
  const [open, setOpen] = useState<"change" | "stop" | "take_over" | null>(null);
  const { sending, error: failed, send } = useSending();
  if (error === "not_found") return null;
  const target = value?.settings.target ?? null;
  const looking = value?.looking ?? false;
  const close = () => {
    setOpen(null);
  };
  const change = () => {
    setOpen("change");
  };
  return (
    <section className="settings card" aria-labelledby="copy">
      <h3 id="copy">
        <Icon name="second" />
        {text("copy2")}
      </h3>
      <p>{text("copy2.text")}</p>
      {!value && <Waiting error={error} retry={reload} />}
      {value && target === null && (
        <div className="actions at-start">
          <button type="button" className="quiet" onClick={change}>
            {text("copy2.set_up")}
          </button>
        </div>
      )}
      {value && target !== null && (
        <>
          <State status={value} />
          {value.running && (
            <StoreProgress
              progress={value.running}
              label={text(looking ? "copy2.looking" : "copy2.running")}
            />
          )}
          <div className="actions at-start">
            {value.error === "not_prepared" ? (
              <button
                type="button"
                disabled={sending}
                onClick={() => void send(prepareCopy).then(reload)}
              >
                {text("copy2.prepare")}
              </button>
            ) : value.error === "foreign" ? (
              <button
                type="button"
                onClick={() => {
                  setOpen("take_over");
                }}
              >
                {text("copy2.take_over")}
              </button>
            ) : (
              // What can be done there is not known before the server has looked.
              (!looking || value.completeAt !== null) && (
                <button
                  type="button"
                  className="quiet"
                  disabled={sending || value.running !== null}
                  onClick={() => void send(startCopy).then(reload)}
                >
                  {text("copy2.start")}
                </button>
              )
            )}
            <button type="button" className="quiet" onClick={change}>
              {text("edit")}
            </button>
            <button
              type="button"
              className="quiet danger-text"
              onClick={() => {
                setOpen("stop");
              }}
            >
              {text("switch_off")}
            </button>
          </div>
        </>
      )}
      <div role="alert">
        <ErrorText error={failed} />
      </div>
      {open === "change" && value && (
        <Target
          status={value}
          close={close}
          done={() => {
            close();
            void reload();
          }}
        />
      )}
      {open === "take_over" && (
        <Confirm
          title={text("copy2.take_over.title")}
          action={text("copy2.take_over")}
          request={prepareCopy}
          done={() => {
            close();
            void reload();
          }}
          close={close}
        >
          {text("copy2.take_over.text")}
        </Confirm>
      )}
      {open === "stop" && value && (
        <PasswordDialog
          title={text("copy2.stop")}
          action={text("switch_off")}
          danger
          request={(identity) => saveCopy({ ...value.settings, target: null }, identity)}
          done={() => {
            close();
            void reload();
          }}
          close={close}
        >
          {text("copy2.stop.text")}
        </PasswordDialog>
      )}
    </section>
  );
}

function State({ status }: { status: CopyStatus }) {
  const { error, completeAt, snapshots, settings, lowering } = status;
  const target = settings.target;
  const looking = status.looking && completeAt === null;
  const held =
    completeAt === null
      ? text(looking ? "copy2.looking" : "copy2.never")
      : text("copy2.facts", { when: ago(completeAt, serverNow()), count: snapshots });
  const place =
    target?.type === "s3" ? `${target.bucket}, ${target.endpoint}` : text("copy2.folder");
  return (
    <div className={error === null ? "setting-state" : "notice setting-state"}>
      {error !== null && (
        <p>
          <strong>
            {text(
              error === "not_prepared" && target?.type === "s3"
                ? "copy2.bucket.not_prepared"
                : `copy2.error.${error}`,
            )}
          </strong>
        </p>
      )}
      {error === null && completeAt !== null && <p className="ok-line">{text("copy2.good")}</p>}
      {/* While it runs, its bar says so. */}
      {!(looking && status.running) && (
        <p className="muted" role={looking ? "status" : undefined}>
          {held}
        </p>
      )}
      <p className="muted break">{place}</p>
      {lowering && (
        <p>
          {text("copy2.lowering", {
            when: dateTime(lowering.from * 1000),
            before: text("lock.days", { count: lowering.days }),
            after: text("lock.days", { count: settings.keepDeletedDays }),
          })}
        </p>
      )}
    </div>
  );
}

const NEW_BUCKET: BucketTarget = {
  type: "s3",
  endpoint: "",
  region: "",
  bucket: "",
  prefix: "",
  accessKey: "",
  secretKey: "",
};

interface TargetProps {
  status: CopyStatus;
  close: () => void;
  done: () => void;
}

/** Where the copy goes. A folder is named when the server is started, so here it is only chosen. */
function Target({ status, close, done }: TargetProps) {
  const { settings, folderAvailable } = status;
  const old = settings.target;
  const [type, setType] = useState(old?.type ?? (folderAvailable ? "folder" : "s3"));
  const [bucket, setBucket] = useState(old?.type === "s3" ? old : NEW_BUCKET);
  const [secret, setSecret] = useState("");
  const [days, setDays] = useState(String(settings.keepDeletedDays));
  const { sending, error, send } = useSending();
  const { confirming, question } = useConfirming();
  const set = (name: Exclude<keyof BucketTarget, "type">) => (value: string) => {
    setBucket({ ...bucket, [name]: value });
  };
  // The server sends a stored key only to the place it was entered for.
  const hasSecret =
    old?.type === "s3" &&
    old.endpoint === bucket.endpoint &&
    old.bucket === bucket.bucket &&
    old.accessKey === bucket.accessKey;
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const wanted: CopySettings = {
      target:
        type === "folder"
          ? { type }
          : { ...bucket, secretKey: secret === "" && hasSecret ? SECRET_KEPT : secret },
      keepDeletedDays: Number(days),
    };
    const answer = await send(() => confirming((identity) => saveCopy(wanted, identity)));
    if (answer?.ok) done();
  };
  return (
    <Dialog title={text("copy2")} close={close} wide>
      <form onSubmit={(event) => void submit(event)}>
        <div className="content-choices" role="radiogroup" aria-label={text("copy2.where")}>
          <Choice
            name="copy-target"
            checked={type === "folder"}
            disabled={!folderAvailable}
            choose={() => {
              setType("folder");
            }}
            label={text("copy2.folder")}
            hint={text(folderAvailable ? "copy2.folder.hint" : "copy2.folder.missing")}
          />
          <Choice
            name="copy-target"
            checked={type === "s3"}
            choose={() => {
              setType("s3");
            }}
            label={text("copy2.bucket")}
            hint={text("copy2.bucket.hint")}
          />
        </div>
        {type === "s3" && (
          <div className="field-pairs">
            <div className="whole">
              <Field
                label={text("copy2.endpoint")}
                type="url"
                inputMode="url"
                placeholder="https://s3.example.com"
                value={bucket.endpoint}
                change={set("endpoint")}
                autoComplete="off"
                required
              />
            </div>
            <Field
              label={text("copy2.bucket.name")}
              value={bucket.bucket}
              change={set("bucket")}
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
              required
            />
            <Field
              label={text("copy2.region")}
              value={bucket.region}
              change={set("region")}
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
              required
            />
            <Field
              label={text("copy2.access_key")}
              value={bucket.accessKey}
              change={set("accessKey")}
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
              required
            />
            <Field
              label={text("copy2.secret_key")}
              type="password"
              value={secret}
              change={setSecret}
              autoComplete="new-password"
              placeholder={hasSecret ? text("secret.kept") : undefined}
              required={!hasSecret}
            />
            <div className="whole">
              <Field
                label={text("copy2.prefix")}
                value={bucket.prefix}
                change={set("prefix")}
                autoComplete="off"
                autoCapitalize="off"
                spellCheck={false}
              />
            </div>
          </div>
        )}
        <div className="short-field">
          <Field
            label={text("copy2.keep")}
            hint={text("copy2.keep.hint")}
            type="number"
            inputMode="numeric"
            min={0}
            max={365}
            value={days}
            change={setDays}
            required
          />
        </div>
        <p className="notice">{text("copy2.key")}</p>
        <div role="alert">
          <ErrorText error={error} />
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" disabled={sending}>
            {text("save")}
          </button>
        </div>
      </form>
      {question}
    </Dialog>
  );
}
