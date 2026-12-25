import { useId, useState, type SubmitEvent } from "react";

import { setLook, type Device, type DeviceLook } from "./api";
import { Icon } from "./Icon";
import { groupNames, groupTyped, MAX_GROUP_CHARS, positionIn } from "./look";
import { text } from "./text";
import { Dialog, ErrorText, Field, useSending } from "./ui";
import { DeviceColor, DeviceIcon } from "./wire";

/** The sign of a computer, on a ground of its color once it has one. */
export function LookIcon({ look: { icon, color } }: { look: Pick<DeviceLook, "icon" | "color"> }) {
  return color === "none" ? (
    <Icon name={icon} />
  ) : (
    <span className="look-icon" data-color={color}>
      <Icon name={icon} />
    </span>
  );
}

interface LookDialogProps {
  device: Device;
  /** All of them: their groups are offered. */
  devices: Device[];
  close: () => void;
  done: () => void;
}

export function LookDialog({ device, devices, close, done }: LookDialogProps) {
  const [typed, setTyped] = useState(device.look.group ?? "");
  const [icon, setIcon] = useState(device.look.icon);
  const [color, setColor] = useState(device.look.color);
  const { sending, error, send } = useSending();
  const id = useId();
  const known = groupNames(devices);
  const usual = [text("look.group.home"), text("look.group.work"), text("look.group.family")];
  const offered = [
    ...known,
    ...usual.filter((name) => !known.includes(groupTyped(name, known) ?? "")),
  ];
  const group = groupTyped(typed, known);
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const position = positionIn(device, devices, group);
    const answer = await send(() => setLook(device.id, { group, icon, color, position }));
    if (answer?.ok) done();
  };
  return (
    <Dialog title={text("look")} close={close}>
      <form className="look" onSubmit={(event) => void submit(event)}>
        {/* What it will look like. */}
        <p className="look-preview">
          <LookIcon look={{ icon, color }} />
          <strong>{device.name}</strong>
          {group !== null && <span className="muted">{group}</span>}
        </p>
        <Field
          label={text("look.group")}
          hint={text("look.group.hint")}
          value={typed}
          change={setTyped}
          maxLength={MAX_GROUP_CHARS}
          autoComplete="off"
        />
        <div className="chips" role="group" aria-label={text("look.group.offered")}>
          {offered.map((name) => (
            <button
              key={name}
              type="button"
              className="chip"
              aria-pressed={group === name}
              onClick={() => {
                setTyped(group === name ? "" : name);
              }}
            >
              {name}
            </button>
          ))}
        </div>
        <fieldset>
          <legend>{text("look.icon")}</legend>
          <div className="chips">
            {DeviceIcon.map((one) => (
              <label key={one} className="chip">
                <input
                  type="radio"
                  className="unseen"
                  name={`${id}-icon`}
                  checked={icon === one}
                  onChange={() => {
                    setIcon(one);
                  }}
                />
                <Icon name={one} />
                {text(`look.icon.${one}`)}
              </label>
            ))}
          </div>
        </fieldset>
        <fieldset>
          <legend>{text("look.color")}</legend>
          <div className="chips">
            {DeviceColor.map((one) => (
              <label key={one} className="chip">
                <input
                  type="radio"
                  className="unseen"
                  name={`${id}-color`}
                  checked={color === one}
                  onChange={() => {
                    setColor(one);
                  }}
                />
                <span className="swatch" data-color={one} />
                {text(`look.color.${one}`)}
              </label>
            ))}
          </div>
        </fieldset>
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
    </Dialog>
  );
}
