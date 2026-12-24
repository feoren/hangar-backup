import { useId, useState, type SubmitEvent } from "react";

import { restoreImage, type Device, type DiskId, type Run } from "./api";
import { DiskPicker } from "./DiskPicker";
import { canWriteDisks, confirms, diskError, wordsFor, type Disk, type DiskWords } from "./disks";
import { bytes, dateTime } from "./format";
import { plain } from "./paths";
import { navigate } from "./router";
import { text } from "./text";
import { Dialog, Field, useSending } from "./ui";

interface DiskRestoreDialogProps {
  /** The backup of the disk. */
  run: Run;
  /** The device the disk is from. */
  source: Device;
  devices: Device[];
  /** The disk the backup is from. */
  disk: DiskId;
  close: () => void;
}

interface Target {
  disk: Disk;
  words: DiskWords;
}

/**
 * Writes the image of a disk to another whole disk. Everything on that one is lost, so its name has
 * to be typed, one that fits no other disk of that computer.
 */
export function DiskRestoreDialog(props: DiskRestoreDialogProps) {
  const { run, source, devices, disk: from, close } = props;
  const able = devices.filter(canWriteDisks);
  const [device, setDevice] = useState(able.find(({ id }) => id === source.id) ?? able[0]);
  const [target, setTarget] = useState<Target | null>(null);
  const [typed, setTyped] = useState("");
  const { sending, error, send } = useSending();
  const id = useId();
  const ready = target !== null && confirms(typed, target.words);

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    if (!ready || !device) return;
    const { path, id: disk } = target.disk;
    const answer = await send(() =>
      restoreImage(run.id, { deviceId: device.id, target: path, overwrite: true, disk }),
    );
    if (answer?.ok) navigate(`/restores/${String(answer.value.id)}`);
  };

  return (
    <Dialog title={text("disk.write")} close={close} wide>
      <form className="restore-form" onSubmit={(event) => void submit(event)}>
        <p className="muted">
          {text("restore.source", { job: run.jobName, when: dateTime(run.startedAt * 1000) })}
        </p>
        {!device && <p className="notice">{text("disk.write.nowhere")}</p>}
        {device && (able.length > 1 || device.id !== source.id) && (
          <div className="field">
            <label htmlFor={`${id}-device`}>{text("disk.write.device")}</label>
            <select
              id={`${id}-device`}
              value={device.id}
              onChange={(event) => {
                setDevice(able.find((known) => String(known.id) === event.target.value));
                setTarget(null);
                setTyped("");
              }}
            >
              {able.map((known) => (
                <option key={known.id} value={known.id}>
                  {known.name}
                </option>
              ))}
            </select>
          </div>
        )}
        {device && (
          <DiskPicker
            key={device.id}
            device={device}
            purpose="restore"
            chosen={target?.disk.id ?? null}
            choose={(chosen, all) => {
              setTarget({ disk: chosen, words: wordsFor(chosen, all) });
              setTyped("");
            }}
            least={from.bytes}
            origin={from}
          />
        )}
        {target && device && (
          <Confirmation
            target={target}
            device={device}
            from={source}
            least={from.bytes}
            typed={typed}
            change={setTyped}
          />
        )}
        <div role="alert">{error && <p className="error">{text(diskError(error))}</p>}</div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text(device ? "cancel" : "close")}
          </button>
          {device && (
            <button type="submit" className="danger" disabled={sending || !ready}>
              {text("disk.write.submit")}
            </button>
          )}
        </div>
      </form>
    </Dialog>
  );
}

interface ConfirmationProps {
  target: Target;
  device: Device;
  /** The device the disk is from. */
  from: Device;
  least: number;
  typed: string;
  change: (typed: string) => void;
}

function Confirmation({ target, device, from, least, typed, change }: ConfirmationProps) {
  const { disk, words } = target;
  const name = plain(disk.model.trim()) || text("disk.unnamed");
  const serial = plain(words.serial);
  return (
    <>
      <div className="disk-lost" aria-live="polite">
        <p>
          <strong>
            {text("disk.write.lost", {
              disk: name,
              size: bytes(disk.id.bytes),
              device: device.name,
            })}
          </strong>
        </p>
        <p>{text("disk.write.lost.text")}</p>
      </div>
      <ul className="disk-notes">
        {disk.id.bytes > least && <li>{text("disk.write.larger")}</li>}
        {from.platform === "windows" && <li>{text("disk.write.bitlocker")}</li>}
      </ul>
      <Field
        label={text("disk.confirm")}
        hint={
          words.model === null
            ? text("disk.confirm.serial", { serial })
            : text("disk.confirm.both", { model: plain(words.model), serial })
        }
        value={typed}
        change={change}
        autoComplete="off"
        autoCapitalize="off"
        spellCheck={false}
        required
      />
    </>
  );
}
