// What a search through all backups found on one device, and what can be done with it.

import { useState } from "react";

import { fetchRun, fileAddress, type Device, type Job, type Run } from "./api";
import { useDownload } from "./download";
import { zipAddress, type FoundFile } from "./ease";
import { FileIcon } from "./FileIcon";
import { FileRow, SaveLink } from "./FileRow";
import { bytes, dateTime } from "./format";
import { Icon } from "./Icon";
import { lastName, parentOf, shownPath } from "./paths";
import { PreviewDialog, type PreviewFile } from "./Preview";
import { RestoreDialog } from "./RestoreDialog";
import { useRights } from "./rights";
import { Link, snapshotAddress, versionsAddress } from "./router";
import type { Picked } from "./selection";
import { ShareDialog } from "./Shares";
import { text } from "./text";
import { ErrorText, useSending } from "./ui";

interface FoundListProps {
  found: FoundFile[];
  device: Device;
  devices: Device[];
  /** Those of the device. */
  jobs: Job[];
}

export function FoundList({ found, device, devices, jobs }: FoundListProps) {
  const { manage } = useRights();
  const [preview, setPreview] = useState<{ files: PreviewFile[]; start: number } | null>(null);
  const [restoring, setRestoring] = useState<{ run: Run; chosen: Picked[] } | null>(null);
  const [sharing, setSharing] = useState<PreviewFile | null>(null);
  const { sending, error, send } = useSending();
  const take = async (snapshot: number, picked: Picked) => {
    const answer = await send(() => fetchRun(snapshot));
    if (answer?.ok) setRestoring({ run: answer.value, chosen: [picked] });
  };
  const open = (one: FoundFile) => {
    const files = found.filter(({ type }) => type === "file");
    setPreview({
      files: files.map(({ snapshotId, path, size, backedUpAt }) => ({
        snapshot: snapshotId,
        path,
        size,
        backedUpAt,
      })),
      start: files.indexOf(one),
    });
  };
  return (
    <>
      <div role="alert">
        <ErrorText error={error} />
      </div>
      <ul className="entries">
        {found.map((one) => (
          <FoundRow
            key={one.path}
            one={one}
            device={device}
            job={jobs.length > 1 ? jobs.find((job) => job.id === one.jobId)?.name : undefined}
            busy={sending}
            open={() => {
              open(one);
            }}
            take={() => void take(one.snapshotId, one)}
          />
        ))}
      </ul>
      {preview && (
        <PreviewDialog
          {...preview}
          source={device}
          restore={({ snapshot, path, size }) => {
            setPreview(null);
            void take(snapshot, { path, type: "file", size });
          }}
          share={
            manage
              ? (file) => {
                  setPreview(null);
                  setSharing(file);
                }
              : undefined
          }
          close={() => {
            setPreview(null);
          }}
        />
      )}
      {restoring && (
        <RestoreDialog
          {...restoring}
          source={device}
          devices={devices}
          close={() => {
            setRestoring(null);
          }}
        />
      )}
      {sharing && (
        <ShareDialog
          file={sharing}
          platform={device.platform}
          close={() => {
            setSharing(null);
          }}
        />
      )}
    </>
  );
}

interface FoundRowProps {
  one: FoundFile;
  device: Device;
  /** Named only where there is more than one. */
  job: string | undefined;
  busy: boolean;
  open: () => void;
  take: () => void;
}

function FoundRow({ one, device, job, busy, open, take }: FoundRowProps) {
  const { path, type, size, snapshotId, inNewest } = one;
  const href = type === "file" ? fileAddress(snapshotId, path) : zipAddress(snapshotId, path);
  const download = useDownload(href);
  const name = shownPath(lastName(path), device.platform);
  const folder = parentOf(path);
  const facts = [
    size !== null && bytes(size),
    text("versions.from", { when: dateTime(one.backedUpAt * 1000) }),
    job,
  ].filter((fact) => fact !== false && fact !== undefined);
  return (
    <FileRow
      type={type}
      name={name}
      to={type === "directory" ? snapshotAddress(snapshotId, path) : undefined}
      open={type === "file" ? open : undefined}
      mark={
        <>
          <span className="change-kind" data-what={inNewest ? "there" : "removed"}>
            {text(inNewest ? "search.there" : "search.gone")}
          </span>
          {download.said}
        </>
      }
      actions={
        <>
          {type === "file" && (
            <Link
              to={versionsAddress(device.id, path)}
              className="button quiet download"
              label={text("versions.of", { name })}
              title={text("versions.of", { name })}
            >
              <Icon name="versions" />
            </Link>
          )}
          {type !== "symlink" && (
            <SaveLink
              href={href}
              download={type === "file" ? lastName(path) : `${lastName(path)}.zip`}
              label={text(type === "file" ? "browse.download" : "zip.of", { name })}
              zip={type === "directory"}
              start={download.start}
            />
          )}
          <button
            type="button"
            className="quiet take"
            disabled={busy}
            aria-label={`${text("restore")}: ${name}`}
            onClick={take}
          >
            <FileIcon name="restore" />
            <span>{text("restore")}</span>
          </button>
        </>
      }
    >
      {folder !== null && (
        <>
          <Link to={snapshotAddress(snapshotId, folder)} className="entry-place">
            {shownPath(folder, device.platform)}
          </Link>
          {", "}
        </>
      )}
      {facts.join(", ")}
    </FileRow>
  );
}
