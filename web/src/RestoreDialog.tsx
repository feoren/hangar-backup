import { useState, type SubmitEvent } from "react";

import { restore, type Device } from "./api";
import { FolderPicker } from "./FolderPicker";
import { count, dateTime } from "./format";
import { shownPath } from "./paths";
import { navigate } from "./router";
import { text } from "./text";
import { Choice, Dialog, ErrorText, useSending } from "./ui";

interface RestoreDialogProps {
  snapshot: number;
  /** The device the backup is from. */
  source: Device;
  devices: Device[];
  /** Empty means everything. */
  paths: string[];
  close: () => void;
}

export function RestoreDialog({ snapshot, source, devices, paths, close }: RestoreDialogProps) {
  const [device, setDevice] = useState(source);
  const [original, setOriginal] = useState(false);
  const [folder, setFolder] = useState<string | null>(null);
  const [overwrite, setOverwrite] = useState(false);
  const [picking, setPicking] = useState(false);
  const { sending, error, send } = useSending();
  const samePlatform = device.platform === source.platform;
  const toOriginal = original && samePlatform;

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() =>
      restore(snapshot, {
        deviceId: device.id,
        paths,
        folder: toOriginal ? null : folder,
        overwrite,
      }),
    );
    if (answer?.ok) navigate(`/restores/${String(answer.value.id)}`);
  };

  // Devices name themselves, so two can have the same name.
  const label = ({ name, osVersion, enrolledAt, online }: Device) => {
    if (devices.filter((other) => other.name === name).length < 2) return name;
    const since = `${text("device.since")} ${dateTime(enrolledAt * 1000)}`;
    return `${name} (${osVersion}, ${since}, ${text(online ? "device.online" : "device.offline")})`;
  };

  return (
    <>
      <Dialog title={text("restore")} close={close} wide>
        <form onSubmit={(event) => void submit(event)}>
          <p>
            {paths.length === 0
              ? text("restore.what.all")
              : text("restore.what.chosen", { count: count(paths.length) })}
          </p>
          {paths.length > 0 && (
            <ul className="paths chosen">
              {paths.map((path) => (
                <li key={path}>
                  <code>{shownPath(path, source.platform)}</code>
                </li>
              ))}
            </ul>
          )}
          {devices.length > 1 && (
            <div className="field">
              <label htmlFor="restore-device">{text("restore.device")}</label>
              <select
                id="restore-device"
                value={device.id}
                onChange={(event) => {
                  const other = devices.find((known) => String(known.id) === event.target.value);
                  setDevice(other ?? source);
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
          <fieldset>
            <legend>{text("restore.where")}</legend>
            <Choice
              name="where"
              checked={!toOriginal}
              choose={() => {
                setOriginal(false);
              }}
              label={text("restore.folder")}
              hint={
                folder === null ? text("restore.folder.hint") : shownPath(folder, device.platform)
              }
            />
            {!toOriginal && (
              <button
                type="button"
                className="quiet"
                onClick={() => {
                  setPicking(true);
                }}
              >
                {text("restore.folder.choose")}
              </button>
            )}
            <Choice
              name="where"
              checked={toOriginal}
              choose={() => {
                setOriginal(true);
              }}
              label={text("restore.original")}
              hint={text(samePlatform ? "restore.original.hint" : "error.platform")}
              disabled={!samePlatform}
            />
          </fieldset>
          <fieldset>
            <legend>{text("restore.existing")}</legend>
            <Choice
              name="existing"
              checked={!overwrite}
              choose={() => {
                setOverwrite(false);
              }}
              label={text("restore.keep")}
              hint={text("restore.keep.hint")}
            />
            <Choice
              name="existing"
              checked={overwrite}
              choose={() => {
                setOverwrite(true);
              }}
              label={text("restore.overwrite")}
            />
            <div role="alert">
              {overwrite && <p className="notice">{text("restore.overwrite.lost")}</p>}
            </div>
          </fieldset>
          {!device.online && <p className="notice">{text("run.waits")}</p>}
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
              disabled={sending || (!toOriginal && folder === null)}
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
