import { useId, useState, type SubmitEvent } from "react";

import { restoreImage, type Device, type Run } from "./api";
import { dateTime, bytes } from "./format";
import { IMAGE_EXAMPLES, imageError, isDevicePath, isImagePath } from "./image";
import { plain } from "./paths";
import { navigate } from "./router";
import { text } from "./text";
import { Dialog, useSending } from "./ui";

interface ImageRestoreDialogProps {
  /** The backup of the image. */
  run: Run;
  /** The device the image is from. */
  source: Device;
  devices: Device[];
  close: () => void;
}

/** What is wrong with a target as typed, or `null` when it can be sent. */
function targetProblem(typed: string, device: Device) {
  if (typed === "") return null;
  // Only files for now: the agent refuses a drive, which could hold the running system.
  if (isDevicePath(typed)) return "image.target.drive" as const;
  return isImagePath(typed, device.platform) ? null : ("image.path.wrong" as const);
}

/**
 * Writes an image back into a file the admin names, never anywhere else. A file that is there stays
 * as it is unless overwriting is ticked, which starts unticked; what happens is said in plain words
 * before anything is sent.
 */
export function ImageRestoreDialog({ run, source, devices, close }: ImageRestoreDialogProps) {
  // The device the image is from could read it; another one only when its agent says it can.
  const able = devices.filter(
    (known) => !known.detached && (known.id === source.id || known.canImage),
  );
  const [device, setDevice] = useState(source.detached ? (able[0] ?? source) : source);
  const [target, setTarget] = useState("");
  const [overwrite, setOverwrite] = useState(false);
  const { sending, error, send } = useSending();
  const id = useId();
  const typed = target.trim();
  const problem = targetProblem(typed, device);
  const ready = typed !== "" && problem === null && !device.detached;
  const size = bytes(run.stats.bytes);
  const when = dateTime(run.startedAt * 1000);

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    if (!ready) return;
    const answer = await send(() =>
      restoreImage(run.id, { deviceId: device.id, target: typed, overwrite }),
    );
    if (answer?.ok) navigate(`/restores/${String(answer.value.id)}`);
  };

  const plan = ready
    ? text(overwrite ? "image.plan.overwrite" : "image.plan.keep", {
        target: plain(typed),
        device: device.name,
        size,
      })
    : text("image.plan.pick");
  const described = [`${id}-hint`, problem === null ? "" : `${id}-error`].join(" ").trim();

  return (
    <Dialog title={text("image.restore")} close={close} wide>
      <form className="restore-form" onSubmit={(event) => void submit(event)}>
        <p className="muted">{text("restore.source", { job: run.jobName, when })}</p>
        {device.detached && <p className="notice">{text("restore.no_device")}</p>}
        {(able.length > 1 || (source.detached && able.length > 0)) && (
          <div className="field">
            <label htmlFor={`${id}-device`}>{text("restore.device")}</label>
            <select
              id={`${id}-device`}
              value={device.id}
              onChange={(event) => {
                const other = able.find((known) => String(known.id) === event.target.value);
                setDevice(other ?? device);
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
        <div className="field">
          <label htmlFor={`${id}-target`}>{text("image.target")}</label>
          <input
            id={`${id}-target`}
            value={target}
            spellCheck={false}
            autoComplete="off"
            autoCapitalize="off"
            required
            aria-invalid={problem !== null || undefined}
            aria-describedby={described}
            onChange={(event) => {
              setTarget(event.target.value);
            }}
          />
          <small id={`${id}-hint`}>
            {text("image.target.hint", {
              device: device.name,
              example: IMAGE_EXAMPLES[device.platform],
            })}
          </small>
          {problem !== null && (
            <p id={`${id}-error`} className="error">
              {text(problem)}
            </p>
          )}
        </div>
        <label className="choice">
          <input
            type="checkbox"
            checked={overwrite}
            aria-describedby={`${id}-overwrite`}
            onChange={(event) => {
              setOverwrite(event.target.checked);
            }}
          />
          <span>
            {text("image.overwrite")}
            <small id={`${id}-overwrite`}>{text("image.overwrite.hint", { size })}</small>
          </span>
        </label>
        <div className="restore-plan" aria-live="polite">
          <p>{plan}</p>
          {overwrite && <p className="notice">{text("image.overwrite.lost")}</p>}
          {!device.online && <p className="notice">{text("run.waits")}</p>}
        </div>
        <div role="alert">{error && <p className="error">{text(imageError(error))}</p>}</div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button
            type="submit"
            className={overwrite ? "danger" : undefined}
            disabled={sending || !ready}
          >
            {text(overwrite ? "image.submit.overwrite" : "image.restore")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
