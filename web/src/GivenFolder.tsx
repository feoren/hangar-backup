import { useEffect, useState } from "react";

import { fetchJobs, type Device } from "./api";
import { pathBelow, shownPath } from "./paths";
import { text } from "./text";
import { Field, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

interface GivenFolderProps {
  device: Device;
  /** Hears of the folder as it stands now, or `null` while there is none. */
  choose: (folder: string | null) => void;
}

/** A folder for somebody who may not look around on the computer: one its jobs back up, and what
 * they name below it. */
export function GivenFolder({ device, choose }: GivenFolderProps) {
  const { value: jobs, error, reload } = useLoaded(fetchJobs, null);
  const [picked, setPicked] = useState<string | null>(null);
  const [below, setBelow] = useState("");
  const own = jobs?.filter((job) => job.deviceId === device.id && !job.image) ?? [];
  const folders = [...new Set(own.flatMap(({ paths }) => paths))].sort();
  const start = picked ?? folders[0] ?? null;
  const folder = start === null ? null : pathBelow(start, below, device.platform);
  useEffect(() => {
    choose(folder);
  }, [choose, folder]);
  if (!jobs) return <Waiting error={error} retry={reload} />;
  if (start === null) return <p className="notice">{text("given.folder.none")}</p>;
  return (
    <div className="given-folder">
      <div className="field">
        <label htmlFor="given-folder">{text("given.folder")}</label>
        <select
          id="given-folder"
          value={start}
          onChange={(event) => {
            setPicked(event.target.value);
          }}
        >
          {folders.map((path) => (
            <option key={path} value={path}>
              {shownPath(path, device.platform)}
            </option>
          ))}
        </select>
      </div>
      <Field
        label={text("given.below")}
        problem={folder === null ? text("error.target") : undefined}
        value={below}
        change={setBelow}
        autoComplete="off"
        autoCapitalize="off"
        spellCheck={false}
      />
    </div>
  );
}
