// A file of a backup, looked at right here. Nothing of it becomes part of the page: a picture and a
// PDF are loaded by the browser as what they are, everything else is shown as plain text.

import { useCallback, useEffect, useRef, useState } from "react";

import { fileAddress, type Device } from "./api";
import { fetchPreview } from "./ease";
import { useDownload } from "./download";
import { FileIcon } from "./FileIcon";
import { bytes, count, dateTime } from "./format";
import { Icon } from "./Icon";
import { lastName, shownPath } from "./paths";
import { Link, versionsAddress } from "./router";
import { text } from "./text";
import { Dialog, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

/** A file in the backup to show it from. */
export interface PreviewFile {
  snapshot: number;
  path: string;
  size: number | null;
  /** When that backup was made, in seconds. */
  backedUpAt: number;
}

interface PreviewProps {
  /** The files around it, for going on with the arrow keys. */
  files: PreviewFile[];
  /** The one to begin with. */
  start: number;
  source: Device;
  restore: (file: PreviewFile) => void;
  /** Makes a link to it, for the admin. */
  share?: ((file: PreviewFile) => void) | undefined;
  close: () => void;
}

export function PreviewDialog({ files, start, source, restore, share, close }: PreviewProps) {
  const [at, setAt] = useState(start);
  const last = files.length - 1;
  const view = useRef<HTMLDivElement>(null);
  const turn = useCallback(
    (step: 1 | -1) => {
      // The text that is read goes with its file: the focus waits here for the next one.
      if (view.current?.contains(document.activeElement)) view.current.focus();
      setAt((now) => Math.min(last, Math.max(0, now + step)));
    },
    [last],
  );
  useEffect(() => {
    const press = (event: KeyboardEvent) => {
      if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      if (event.key === "ArrowLeft") turn(-1);
      if (event.key === "ArrowRight") turn(1);
    };
    document.addEventListener("keydown", press);
    return () => {
      document.removeEventListener("keydown", press);
    };
  }, [turn]);
  const file = files[at];
  const href = file ? fileAddress(file.snapshot, file.path) : "";
  const download = useDownload(href);
  if (!file) return null;
  const name = shownPath(lastName(file.path), source.platform);
  const where = text("preview.position", { at: count(at + 1), all: count(files.length) });
  const facts = [
    file.size !== null && bytes(file.size),
    text("versions.from", { when: dateTime(file.backedUpAt * 1000) }),
  ].filter((fact) => fact !== false);
  return (
    <Dialog title={name} close={close} large>
      <p className="muted preview-facts">{facts.join(", ")}</p>
      <div ref={view} className="preview" tabIndex={-1}>
        <Content key={`${String(file.snapshot)} ${file.path}`} file={file} name={name} />
      </div>
      {/* The title changes in silence: this says where the arrow keys led. */}
      <p role="status" className="unseen">
        {`${name}, ${where}`}
      </p>
      {download.said && <p className="preview-said">{download.said}</p>}
      <div className="preview-end">
        {files.length > 1 && (
          // Not `disabled` at the ends: the focus on a button would be lost with it.
          <div className="preview-turn">
            <button
              type="button"
              className="quiet"
              aria-label={text("preview.before")}
              title={text("preview.before")}
              aria-disabled={at === 0}
              onClick={() => {
                turn(-1);
              }}
            >
              <FileIcon name="older" />
            </button>
            <span className="muted">{where}</span>
            <button
              type="button"
              className="quiet"
              aria-label={text("preview.after")}
              title={text("preview.after")}
              aria-disabled={at === last}
              onClick={() => {
                turn(1);
              }}
            >
              <FileIcon name="newer" />
            </button>
          </div>
        )}
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("close")}
          </button>
          <Link to={versionsAddress(source.id, file.path)} className="button quiet">
            <Icon name="versions" />
            {text("versions")}
          </Link>
          {share && (
            <button
              type="button"
              className="quiet"
              onClick={() => {
                share(file);
              }}
            >
              <FileIcon name="share" />
              {text("share")}
            </button>
          )}
          <a
            className="button quiet"
            href={href}
            download={lastName(file.path)}
            onClick={download.start}
          >
            <FileIcon name="download" />
            {text("download")}
          </a>
          <button
            type="button"
            onClick={() => {
              restore(file);
            }}
          >
            <FileIcon name="restore" />
            {text("restore")}
          </button>
        </div>
      </div>
    </Dialog>
  );
}

export function Content({ file, name }: { file: PreviewFile; name: string }) {
  const { snapshot, path } = file;
  const load = useCallback(() => fetchPreview(snapshot, path), [snapshot, path]);
  const { value, error, reload } = useLoaded(load, null);
  const [failed, setFailed] = useState<"once" | "again" | null>(null);
  if (error === "no_preview" || error === "too_large") {
    return <NoPreview why={text(`error.${error}`)} />;
  }
  if (!value || error) return <Waiting error={error} retry={reload} />;
  switch (value.kind) {
    case "picture":
      return failed === "again" ? (
        <NoPreview why={text("preview.broken")} />
      ) : (
        <img
          src={value.address}
          alt={name}
          onError={() => {
            // The server may just have had no room: asked again, it says so or has some now, at a
            // new address.
            setFailed(failed === null ? "once" : "again");
            if (failed === null) void reload();
          }}
        />
      );
    case "pdf":
      // Phones and some browsers have nothing to show it with; they would leave the frame empty.
      return navigator.pdfViewerEnabled ? (
        <iframe src={value.address} title={name} />
      ) : (
        <NoPreview why={text("preview.pdf")} />
      );
    case "text":
      return value.text === "" ? (
        <p className="empty">{text("preview.empty")}</p>
      ) : (
        <div className="preview-text">
          {value.cut && <p className="notice">{text("preview.cut")}</p>}
          <pre ref={takeFocus} tabIndex={0} aria-label={name} role="region">
            {value.text}
          </pre>
        </div>
      );
  }
}

/** For whoever turned to this file from the text of another one. */
function takeFocus(shown: HTMLElement | null) {
  if (shown && shown.closest(".preview") === document.activeElement) shown.focus();
}

/** No picture of it, but everything else can be done with it. */
function NoPreview({ why }: { why: string }) {
  return (
    <div className="empty no-preview" role="status">
      <FileIcon name="file" size={40} />
      <p>
        <strong>{why}</strong>
      </p>
      <p>{text("preview.instead")}</p>
    </div>
  );
}
