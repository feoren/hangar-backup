import { useLayoutEffect, useRef, useState, type ReactNode, type SubmitEvent } from "react";

import { fileAddress, restore, type Device, type Run } from "./api";
import { useDownload } from "./download";
import { FileIcon } from "./FileIcon";
import { FolderPicker } from "./FolderPicker";
import { GivenFolder } from "./GivenFolder";
import { count, dateTime } from "./format";
import { lastName, shownPath } from "./paths";
import { useRights } from "./rights";
import { navigate } from "./router";
import { summary, type Picked } from "./selection";
import { text } from "./text";
import { Dialog, ErrorText, useSending } from "./ui";

/** What happens to a file that is there already. */
type Existing = "keep" | "overwrite" | "keep_both";

/** Today on this computer's clock, as the copy's name will carry it. */
function today(): string {
  const now = new Date();
  const two = (value: number) => String(value).padStart(2, "0");
  return `${String(now.getFullYear())}-${two(now.getMonth() + 1)}-${two(now.getDate())}`;
}

interface RestoreDialogProps {
  /** The backup. */
  run: Run;
  /** The device the backup is from. */
  source: Device;
  devices: Device[];
  /** Empty means everything. */
  chosen: Picked[];
  /** Whether some of it is known to be there still, in another state. */
  changed?: boolean;
  close: () => void;
}

/** Where to and what happens to files that are there already, said in plain words before anything
 * is sent. The safe way is chosen at the start: nothing that exists is replaced. */
export function RestoreDialog(props: RestoreDialogProps) {
  const { run, source, chosen, changed = false, close } = props;
  const { restoreAnywhere } = useRights();
  // One that was detached takes no order any more; its backups go to another one.
  const devices = props.devices.filter(
    ({ id, detached }) => !detached && (restoreAnywhere || id === source.id),
  );
  const [device, setDevice] = useState(source.detached ? (devices[0] ?? source) : source);
  const [original, setOriginal] = useState(true);
  const [folder, setFolder] = useState<string | null>(null);
  const [existing, setExisting] = useState<Existing>(changed ? "keep_both" : "keep");
  const [day] = useState(today);
  const [picking, setPicking] = useState(false);
  const form = useRef<HTMLFormElement>(null);
  // The browser would start at the first link, the download; the first question comes first.
  useLayoutEffect(() => {
    form.current?.querySelector<HTMLElement>("#restore-device, input[name=where]:checked")?.focus();
  }, []);
  const { sending, error, send } = useSending();
  const samePlace = device.platform === source.platform;
  const toOriginal = original && samePlace;
  // Its agent might write through links, to where a member may not write.
  const outdated = !restoreAnywhere && !device.canNoLinks;
  const able = !device.detached && !outdated;
  const ready = able && (toOriginal || folder !== null);
  const when = dateTime(run.startedAt * 1000);
  // Only an agent that knows it can keep both; another device may not.
  // Into a folder a member may only add.
  const canOverwrite = restoreAnywhere || toOriginal;
  const possible = { keep: true, keep_both: device.canKeepBoth, overwrite: canOverwrite };
  const chosenWay = possible[existing] ? existing : "keep";
  const overwrite = chosenWay === "overwrite";
  const copyLabel = text("restore.copy_label");
  const example = `${text("restore.example_name")} (${copyLabel} ${day}).docx`;

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    if (!ready) return;
    const answer = await send(() =>
      restore(run.id, {
        deviceId: device.id,
        paths: chosen.map(({ path }) => path),
        folder: toOriginal ? null : folder,
        overwrite,
        keepBoth: chosenWay === "keep_both",
        copyLabel,
      }),
    );
    if (answer?.ok) navigate(`/restores/${String(answer.value.id)}`);
  };

  const toFolder = () => {
    setOriginal(false);
    // Nothing else to do there: the picker opens at once.
    if (restoreAnywhere && folder === null) setPicking(true);
  };

  // Devices name themselves, so two can have the same name.
  const label = ({ name, osVersion, enrolledAt, online }: Device) => {
    if (devices.filter((other) => other.name === name).length < 2) return name;
    const since = `${text("device.since")} ${dateTime(enrolledAt * 1000)}`;
    return `${name} (${osVersion}, ${since}, ${text(online ? "device.online" : "device.offline")})`;
  };

  const plan = !ready
    ? able && text("restore.plan.pick")
    : text(`restore.plan.${toOriginal ? "original" : "folder"}.${chosenWay}`, {
        device: device.name,
        folder: folder === null ? "" : shownPath(folder, device.platform),
        when,
        example,
      });

  return (
    <>
      <Dialog title={text("restore")} close={close} wide>
        <form ref={form} className="restore-form" onSubmit={(event) => void submit(event)}>
          <What run={run} source={source} chosen={chosen} when={when} />
          {(devices.length > 1 || (source.detached && devices.length > 0)) && (
            <div className="field">
              <label htmlFor="restore-device">{text("restore.device")}</label>
              <select
                id="restore-device"
                value={device.id}
                onChange={(event) => {
                  const other = devices.find((known) => String(known.id) === event.target.value);
                  setDevice(other ?? device);
                  // The folder was one of the other device.
                  setFolder(null);
                }}
              >
                {devices.map((known) => (
                  <option key={known.id} value={known.id}>
                    {label(known)}
                  </option>
                ))}
              </select>
            </div>
          )}
          {!able && (
            <p className="notice">{text(device.detached ? "restore.no_device" : "given.update")}</p>
          )}
          {able && (
            <>
              <fieldset className="options">
                <legend>{text("restore.where")}</legend>
                <Option
                  name="where"
                  checked={toOriginal}
                  choose={() => {
                    setOriginal(true);
                  }}
                  label={text("restore.original")}
                  hint={text(samePlace ? "restore.original.hint" : "error.platform")}
                  disabled={!samePlace}
                />
                <Option
                  name="where"
                  checked={!toOriginal}
                  choose={toFolder}
                  label={text("restore.other_folder")}
                  hint={
                    folder !== null
                      ? shownPath(folder, device.platform)
                      : text(restoreAnywhere ? "restore.other_folder.hint" : "given.folder.hint")
                  }
                >
                  {!toOriginal && !restoreAnywhere && (
                    <GivenFolder key={device.id} device={device} choose={setFolder} />
                  )}
                  {!toOriginal && restoreAnywhere && (
                    <button
                      type="button"
                      className="quiet"
                      onClick={() => {
                        setPicking(true);
                      }}
                    >
                      {text(folder === null ? "restore.folder.choose" : "restore.folder.change")}
                    </button>
                  )}
                </Option>
              </fieldset>
              <fieldset className="options">
                <legend>{text("restore.existing")}</legend>
                <Option
                  name="existing"
                  checked={chosenWay === "keep"}
                  choose={() => {
                    setExisting("keep");
                  }}
                  label={text("restore.keep")}
                  hint={text("restore.keep.hint")}
                />
                {device.canKeepBoth && (
                  <Option
                    name="existing"
                    checked={chosenWay === "keep_both"}
                    choose={() => {
                      setExisting("keep_both");
                    }}
                    label={text("restore.keep_both")}
                    hint={text("restore.keep_both.hint", { example })}
                  />
                )}
                {canOverwrite && (
                  <Option
                    name="existing"
                    checked={overwrite}
                    choose={() => {
                      setExisting("overwrite");
                    }}
                    label={text("restore.overwrite")}
                    hint={text("restore.overwrite.hint")}
                  />
                )}
              </fieldset>
            </>
          )}
          <div className="restore-plan" aria-live="polite">
            {plan !== false && <p>{plan}</p>}
            {changed && toOriginal && chosenWay === "keep" && (
              <p className="notice">{text("restore.keep.stays")}</p>
            )}
            {overwrite && <p className="notice">{text("restore.overwrite.lost")}</p>}
            {able && !device.online && <p className="notice">{text("run.waits")}</p>}
          </div>
          <div role="alert">
            <ErrorText error={error} />
          </div>
          <div className="actions">
            <button type="button" className="quiet" onClick={close}>
              {text("cancel")}
            </button>
            <button
              type="submit"
              className={overwrite ? "danger" : undefined}
              disabled={sending || !ready}
            >
              {text(overwrite ? "restore.submit.overwrite" : "restore")}
            </button>
          </div>
        </form>
      </Dialog>
      {picking && (
        <FolderPicker
          device={device}
          title={text("restore.folder.choose")}
          several={false}
          chosen={folder === null ? [] : [folder]}
          done={([picked]) => {
            setFolder(picked ?? null);
            setPicking(false);
          }}
          close={() => {
            setPicking(false);
          }}
        />
      )}
    </>
  );
}

interface WhatProps {
  run: Run;
  source: Device;
  chosen: Picked[];
  when: string;
}

/** What comes back, from which backup; a single file can simply be downloaded instead. */
function What({ run, source, chosen, when }: WhatProps) {
  const [first] = chosen;
  const one = chosen.length === 1 && first ? first : null;
  const href = fileAddress(run.id, one?.path ?? "");
  const download = useDownload(href);
  const { files, folders } = summary(chosen);
  const name =
    chosen.length === 0
      ? text("restore.everything")
      : one
        ? shownPath(lastName(one.path), source.platform)
        : text("browse.chosen", { count: count(chosen.length) });
  // One sentence with the link inside it, wherever the language puts the word.
  const [before = "", after = ""] = text("restore.just_download").split("{link}");
  const parts = [
    files > 0 && text("browse.files.some", { count: count(files) }),
    folders > 0 && text("browse.folders.count", { count: count(folders) }),
  ].filter((part) => part !== false);
  return (
    <div className="restore-what">
      <span className="entry-icon" data-type={one?.type ?? "directory"}>
        <FileIcon name={one?.type ?? "directory"} size={24} />
      </span>
      <div>
        <strong>{name}</strong>
        <small>{text("restore.source", { job: run.jobName, when })}</small>
        {one && <small>{shownPath(one.path, source.platform)}</small>}
        {chosen.length > 1 && (
          <details>
            <summary>
              {text("restore.list")} ({parts.join(", ")})
            </summary>
            <ul className="paths chosen">
              {chosen.map(({ path }) => (
                <li key={path}>
                  <code>{shownPath(path, source.platform)}</code>
                </li>
              ))}
            </ul>
          </details>
        )}
        {one?.type === "file" && (
          <p className="muted">
            {before}
            <a href={href} download={lastName(one.path)} onClick={download.start}>
              {text("restore.just_download.link")}
            </a>
            {after}
            {download.said && <> {download.said}</>}
          </p>
        )}
      </div>
    </div>
  );
}

interface OptionProps {
  name: string;
  checked: boolean;
  choose: () => void;
  label: string;
  hint: string;
  disabled?: boolean;
  children?: ReactNode;
}

/** A choice as a whole area to tap, with what it means below it. */
function Option({ name, checked, choose, label, hint, disabled, children }: OptionProps) {
  return (
    <div className="option" data-checked={checked || undefined} data-disabled={disabled}>
      <label>
        <input type="radio" name={name} checked={checked} onChange={choose} disabled={disabled} />
        <span>
          <strong>{label}</strong>
          <small>{hint}</small>
        </span>
      </label>
      {children}
    </div>
  );
}
