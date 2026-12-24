import { useCallback, useState, type ReactNode } from "react";

import { fetchJobs, type Answer, type Device, type DiskId, type ErrorCode, type Run } from "./api";
import { DiskRestoreDialog } from "./DiskRestore";
import { fetchImagePartitions, knowsDisks, type ImagePartition } from "./disks";
import { FileIcon } from "./FileIcon";
import { bytes } from "./format";
import { ImageRestoreDialog } from "./ImageRestore";
import { plain } from "./paths";
import { imageAddress, Link, rescueAddress } from "./router";
import { text } from "./text";
import { Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

interface ImageWaysProps {
  run: Run;
  /** The device the image is from. */
  source: Device;
  devices: Device[];
}

/** What to do with the image that is open: one way for each thing that can have happened. */
export function ImageWays({ run, source, devices }: ImageWaysProps) {
  const { jobId } = run;
  // Only the job knows whether it was a whole disk or one large file.
  const load = useCallback(async (): Promise<Answer<{ disk: DiskId | null }>> => {
    const jobs = await fetchJobs();
    if (!jobs.ok) return jobs;
    const job = jobs.value.find(({ id }) => id === jobId);
    return { ok: true, value: { disk: job?.image?.disk ?? null } };
  }, [jobId]);
  const { value, error, reload } = useLoaded(load, null);
  if (!value) return <Waiting error={error} retry={reload} />;
  return value.disk ? (
    <DiskWays run={run} source={source} devices={devices} disk={value.disk} />
  ) : (
    <FileWays run={run} source={source} devices={devices} />
  );
}

interface WayProps {
  id: string;
  title: string;
  children: ReactNode;
}

function Way({ id, title, children }: WayProps) {
  return (
    <section className="card image-backup" aria-labelledby={id}>
      <h2 id={id}>{title}</h2>
      {children}
    </section>
  );
}

function DiskWays({ run, source, devices, disk }: ImageWaysProps & { disk: DiskId }) {
  const [writing, setWriting] = useState(false);
  return (
    <>
      <p className="muted">{text("disk.ways", { size: bytes(disk.bytes) })}</p>
      <Way id="way-files" title={text("disk.files")}>
        <Partitions run={run} whole />
      </Way>
      <Way id="way-write" title={text("disk.write")}>
        <p>{text("disk.write.text")}</p>
        <button
          type="button"
          onClick={() => {
            setWriting(true);
          }}
        >
          <FileIcon name="restore" />
          {text("disk.write.start")}
        </button>
      </Way>
      {knowsDisks(source) && (
        <Way id="way-rescue" title={text("rescue.why")}>
          <p>{text("rescue.why.text")}</p>
          <Link to={rescueAddress(source.id)} className="button quiet">
            {text("rescue.open")}
          </Link>
        </Way>
      )}
      {writing && (
        <DiskRestoreDialog
          run={run}
          source={source}
          devices={devices}
          disk={disk}
          close={() => {
            setWriting(false);
          }}
        />
      )}
    </>
  );
}

/** The image of a file goes back into a file. When it is one of a disk, files come out of it, too. */
function FileWays({ run, source, devices }: ImageWaysProps) {
  const [restoring, setRestoring] = useState(false);
  return (
    <>
      <section className="card image-backup" aria-label={text("image")}>
        <p>{text("image.backup", { size: bytes(run.stats.bytes) })}</p>
        <button
          type="button"
          onClick={() => {
            setRestoring(true);
          }}
        >
          <FileIcon name="restore" />
          {text("image.restore")}
        </button>
      </section>
      <Partitions run={run} />
      {restoring && (
        <ImageRestoreDialog
          run={run}
          source={source}
          devices={devices}
          close={() => {
            setRestoring(false);
          }}
        />
      )}
    </>
  );
}

/** What a partition is called: its own name, or its number. An image without a table of partitions
 * is one with the number 0. */
export const partitionName = ({ label, number }: Pick<ImagePartition, "label" | "number">) =>
  plain(label?.trim() ?? "") ||
  (number === 0 ? text("disk.partition.only") : text("disk.partition", { number }));

/** Why no files come out of a partition. */
function whyClosed(fileSystem: string | null) {
  if (fileSystem === "BitLocker" || fileSystem === "LUKS") return "disk.partition.encrypted";
  // One the server knows, but could not read.
  return fileSystem === "NTFS" ? "disk.partition.closed" : "disk.partition.ntfs";
}

/** What only says that the image of a file is none of a disk. */
const NO_DISK: readonly (ErrorCode | null)[] = [
  "not_found",
  "not_image",
  "image_damaged",
  "image_unsupported",
];

interface PartitionsProps {
  run: Run;
  /** Of a whole disk: then there is always something to say. The image of a file may hold none. */
  whole?: boolean;
}

function Partitions({ run, whole = false }: PartitionsProps) {
  const load = useCallback(() => fetchImagePartitions(run.id), [run.id]);
  const { value, error, reload } = useLoaded(load, null);
  if (!whole) {
    if (error !== null && !NO_DISK.includes(error)) {
      return (
        <Way id="way-files" title={text("disk.files")}>
          <Waiting error={error} retry={reload} />
        </Way>
      );
    }
    return value?.some(({ readable }) => readable) ? (
      <Way id="way-files" title={text("disk.files")}>
        <PartitionList run={run} partitions={value} />
      </Way>
    ) : null;
  }
  if (!value) return <Waiting error={error} retry={reload} />;
  return value.length === 0 ? (
    <p className="muted">{text("disk.files.none")}</p>
  ) : (
    <PartitionList run={run} partitions={value} />
  );
}

function PartitionList({ run, partitions }: { run: Run; partitions: ImagePartition[] }) {
  // The largest one first: that is where the files are, not in what a system starts from.
  const sorted = [...partitions].sort(
    (one, other) => Number(other.readable) - Number(one.readable) || other.bytes - one.bytes,
  );
  return (
    <>
      <p>{text(sorted[0]?.readable ? "disk.files.text" : "disk.files.unreadable")}</p>
      <ul className="entries">
        {sorted.map((part) => (
          <li key={part.number} className="entry unpicked">
            <span className="entry-icon" data-type={part.readable ? "directory" : "file"}>
              <FileIcon name="directory" />
            </span>
            <span className="entry-name">
              {part.readable ? (
                <Link to={imageAddress(run.id, part.number, null)}>{partitionName(part)}</Link>
              ) : (
                <span>{partitionName(part)}</span>
              )}
              <small>
                {[part.fileSystem, bytes(part.bytes)].filter(Boolean).join(", ")}
                {!part.readable && `. ${text(whyClosed(part.fileSystem))}`}
              </small>
            </span>
          </li>
        ))}
      </ul>
    </>
  );
}
