import { useId } from "react";

import { MOST_HOURS, type Device } from "./api";
import type { ConnectDraft } from "./draft";
import { driveName, hoursOf, startingDrive, type Suggestions } from "./suggestions";
import { text } from "./text";
import { Toggle } from "./ui";

const TWICE_A_DAY = "12";

interface OnConnectFieldsProps {
  device: Device;
  paths: string[];
  known: Suggestions | null;
  connect: ConnectDraft | null;
  change: (connect: ConnectDraft | null) => void;
}

/**
 * A backup as soon as the drive with the folders is connected. The drive follows from the folders:
 * with any other one, the device would find nothing to back up on it.
 */
export function OnConnectFields({ device, paths, known, connect, change }: OnConnectFieldsProps) {
  const id = useId();
  const own = startingDrive(paths, known);
  if (connect === null && (own === null || !device.canDrives)) return null;
  const volume = connect?.volume ?? own?.volume;
  // One that is not connected now has no name here.
  const drive = known?.drives.find((there) => there.volume === volume);
  const wrong = connect !== null && hoursOf(connect.hours) === null;
  return (
    <div className="on-connect">
      <Toggle
        label={text("connect.label", {
          drive: drive ? driveName(drive, device.platform) : text("connect.drive"),
        })}
        hint={text("connect.hint")}
        checked={connect !== null}
        change={(on) => {
          change(on && volume != null ? { volume, hours: TWICE_A_DAY } : null);
        }}
      />
      {connect !== null && (
        <div className="field">
          <label htmlFor={id}>{text("connect.hours")}</label>
          <input
            id={id}
            type="number"
            inputMode="numeric"
            min={1}
            max={MOST_HOURS}
            value={connect.hours}
            aria-invalid={wrong || undefined}
            aria-describedby={wrong ? `${id}-error` : undefined}
            onChange={(event) => {
              change({ ...connect, hours: event.target.value });
            }}
          />
          {wrong && (
            <p id={`${id}-error`} className="error">
              {text("connect.missing")}
            </p>
          )}
        </div>
      )}
      {connect !== null && drive && own !== drive && paths.length > 0 && (
        <p className="notice" role="status">
          {text("connect.apart")}
        </p>
      )}
    </div>
  );
}
