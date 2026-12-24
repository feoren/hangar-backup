import { useCallback, useId, useState } from "react";

import type { Device, DiskId } from "./api";
import { fetchDisks, isSameDisk, type Disk, type DiskPartition } from "./disks";
import type { ChosenDisk } from "./draft";
import { bytes } from "./format";
import type { MessageKey } from "./i18n";
import { plain } from "./paths";
import { text } from "./text";
import { Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

type Purpose = "backup" | "restore";

interface DiskPickerProps {
  device: Device;
  purpose: Purpose;
  /** The disk that is chosen, or the one a job had. */
  chosen: DiskId | null;
  /** With every disk of the computer, to tell them apart. */
  choose: (disk: Disk, all: Disk[]) => void;
  /** What a target has to hold; a smaller one is refused. */
  least?: number;
  /** The disk a backup is from. */
  origin?: DiskId;
}

/** Why a disk cannot be chosen, in words, or `null`. */
function refusalOf(disk: Disk, purpose: Purpose, least: number): string | null {
  const refusal = purpose === "backup" ? disk.noBackup : disk.noRestore;
  if (refusal === "system") return text(`disk.no.system.${purpose}`);
  if (refusal !== null) return text(`disk.no.${refusal}`);
  return disk.id.bytes < least ? text("disk.no.small", { size: bytes(least) }) : null;
}

/**
 * The disks of a computer, asked of it right now. What cannot be chosen is still there, below and
 * with the reason: a disk that is just missing would look like a mistake.
 */
export function DiskPicker(props: DiskPickerProps) {
  const { device, purpose, chosen, choose, least = 0, origin } = props;
  const id = useId();
  const deviceId = device.id;
  const load = useCallback(() => fetchDisks(deviceId), [deviceId]);
  const { value, error, reload } = useLoaded(load, null);
  if (!value) {
    return error === null ? (
      <p role="status" className="muted">
        {text("disk.looking", { device: device.name })}
      </p>
    ) : error === "not_listed" ? (
      <div role="alert">
        <p className="error">{text("disk.not_listed")}</p>
        <button type="button" className="quiet" onClick={() => void reload()}>
          {text("retry")}
        </button>
      </div>
    ) : (
      <Waiting error={error} retry={reload} />
    );
  }
  const all = value.map((disk) => ({ disk, refusal: refusalOf(disk, purpose, least) }));
  const open = all.filter(({ refusal }) => refusal === null);
  const refused = all.filter(({ refusal }) => refusal !== null);
  return (
    <div className="disk-picker">
      {open.length === 0 ? (
        <p className="muted" role="status">
          {text(value.length === 0 ? "disk.none" : "disk.none.open")}
        </p>
      ) : (
        <fieldset className="disks">
          <legend>{text(purpose === "backup" ? "disk.which" : "disk.target")}</legend>
          {open.map(({ disk }, index) => {
            const row = `${id}-${String(index)}`;
            return (
              <label key={`${disk.path}\n${disk.id.serial}`} className="choice disk">
                <input
                  type="radio"
                  name={id}
                  checked={chosen !== null && isSameDisk(disk.id, chosen)}
                  aria-labelledby={`${row}-name`}
                  aria-describedby={`${row}-facts`}
                  onChange={() => {
                    choose(disk, value);
                  }}
                />
                <DiskFacts disk={disk} device={device} row={row} origin={origin} />
              </label>
            );
          })}
        </fieldset>
      )}
      {refused.length > 0 && (
        <div className="disks refused">
          <h3 id={`${id}-refused`}>{text("disk.refused")}</h3>
          <ul aria-labelledby={`${id}-refused`}>
            {refused.map(({ disk, refusal }, index) => (
              <li key={`${disk.path}\n${disk.id.serial}`} className="disk">
                <DiskFacts
                  disk={disk}
                  device={device}
                  row={`${id}-refused-${String(index)}`}
                  origin={origin}
                  refusal={refusal}
                />
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}

interface DiskFactsProps {
  disk: Disk;
  device: Device;
  row: string;
  origin: DiskId | undefined;
  refusal?: string | null;
}

function DiskFacts({ disk, device, row, origin, refusal = null }: DiskFactsProps) {
  const marks: MessageKey[] = [
    ...(disk.system ? (["disk.system"] as const) : []),
    ...(disk.removable ? (["disk.removable"] as const) : []),
    ...(origin && isSameDisk(origin, disk.id) ? (["disk.origin"] as const) : []),
  ];
  const serial = disk.id.serial.trim();
  const facts = [
    bytes(disk.id.bytes),
    serial !== "" && text("disk.serial", { serial: plain(serial) }),
    // On Windows the path is a number nobody knows; elsewhere it is how people name a disk.
    device.platform !== "windows" && plain(disk.path),
  ].filter((fact) => fact !== false);
  return (
    <span className="disk-facts">
      <span id={`${row}-name`} className="disk-name">
        <strong>{plain(disk.model.trim()) || text("disk.unnamed")}</strong>
        {marks.map((mark) => (
          <span key={mark} className="disk-mark">
            {text(mark)}
          </span>
        ))}
      </span>
      {refusal !== null && <span className="disk-refusal">{refusal}</span>}
      <span id={`${row}-facts`} className="disk-more">
        <small>{facts.join(", ")}</small>
        {disk.partitions.length > 0 && (
          <span className="disk-parts">
            {disk.partitions.map((part) => (
              <small key={part.number}>
                <b>{nameOf(part)}</b>{" "}
                {[part.fileSystem, bytes(part.bytes)].filter(Boolean).join(", ")}
              </small>
            ))}
          </span>
        )}
      </span>
    </span>
  );
}

/** Its drive letter or where it is mounted, or else its number. */
const nameOf = ({ mounts, number }: DiskPartition) =>
  mounts.length > 0
    ? mounts.map((mount) => plain(mount.replace(/^([A-Za-z]:)\\$/, "$1"))).join(", ")
    : text("disk.partition", { number });

interface DiskFieldProps {
  device: Device;
  disk: ChosenDisk | null;
  /** A job that exists keeps its disk: the server takes no other one for it. */
  fixed: boolean;
  change: (disk: ChosenDisk, model: string) => void;
}

/** The disk of a job. One that is chosen already stays, also while the computer is off. */
export function DiskField({ device, disk, fixed, change }: DiskFieldProps) {
  const [picking, setPicking] = useState(disk === null);
  return (
    <>
      {device.platform === "linux" && !fixed && <p className="muted">{text("disk.linux")}</p>}
      {!picking && disk ? (
        <>
          <p className="disk-kept">
            <strong>{text("disk.of", { size: bytes(disk.id.bytes) })}</strong>
            <small>
              {text("disk.serial", { serial: plain(disk.id.serial.trim()) })},{" "}
              {text("disk.seen", { path: plain(disk.path) })}
            </small>
          </p>
          {fixed ? (
            <p className="muted">{text("disk.fixed")}</p>
          ) : (
            <button
              type="button"
              className="quiet"
              onClick={() => {
                setPicking(true);
              }}
            >
              {text("disk.other")}
            </button>
          )}
        </>
      ) : (
        <DiskPicker
          device={device}
          purpose="backup"
          chosen={disk?.id ?? null}
          choose={({ path, id, model }) => {
            change({ path, id }, model.trim());
          }}
        />
      )}
      <ul className="disk-notes">
        <li>{text("disk.note.slow")}</li>
        {device.platform === "windows" && <li>{text("disk.note.bitlocker")}</li>}
      </ul>
    </>
  );
}
