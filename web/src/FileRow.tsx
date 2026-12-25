import type { MouseEvent, ReactNode } from "react";

import type { SnapshotEntry } from "./api";
import { FileIcon } from "./FileIcon";
import { Link } from "./router";
import { text } from "./text";
import type { PictureOf } from "./thumbs";

export interface FileRowProps {
  type: SnapshotEntry["type"];
  name: string;
  /** The page a folder opens. */
  to?: string | undefined;
  /** Shows a file. */
  open?: (() => void) | undefined;
  /** Below the name: where it lies, how large it is and when it changed. */
  children: ReactNode;
  /** A word on it that must not be missed, such as "deleted". */
  mark?: ReactNode;
  /** The box that chooses it. */
  pick?: ReactNode;
  chosen?: boolean;
  actions?: ReactNode;
  /** For a tile only: a line shows the sign of its type. */
  picture?: PictureOf | undefined;
}

/** A file or a folder of a backup, wherever a list shows some: its name opens it. */
export function FileRow(props: FileRowProps) {
  const { type, name, to, open, children, mark, pick, chosen, actions } = props;
  return (
    <li
      className={pick === undefined ? "entry unpicked" : "entry"}
      data-chosen={chosen === true ? true : undefined}
    >
      {pick}
      <span className="entry-icon" data-type={type}>
        <FileIcon name={type} />
      </span>
      <span className="entry-name">
        {to !== undefined ? (
          <Link to={to}>{name}</Link>
        ) : open ? (
          <button type="button" className="entry-open" title={text("preview.of")} onClick={open}>
            {name}
          </button>
        ) : (
          <span>{name}</span>
        )}
        <small>{children}</small>
        {mark}
      </span>
      {actions && <span className="entry-actions">{actions}</span>}
    </li>
  );
}

interface PickProps {
  name: string;
  checked: boolean;
  /** Something around it is chosen already. */
  covered?: boolean;
  change: () => void;
}

/** The box before a file or a folder. */
export function PickBox({ name, checked, covered, change }: PickProps) {
  return (
    <label className="pick">
      <input
        type="checkbox"
        aria-label={text("choose", { name })}
        checked={checked}
        disabled={covered}
        onChange={change}
      />
    </label>
  );
}

interface SignLinkProps {
  href: string;
  /** The name of the file it is saved as. */
  download: string;
  label: string;
  zip?: boolean;
  /** Of `useDownload`, which also says why nothing comes: that belongs in `mark`. */
  start: (event: MouseEvent<HTMLAnchorElement>) => void;
}

/** A download as a sign of its own at the end of a line. */
export function SaveLink({ href, download, label, zip, start }: SignLinkProps) {
  return (
    <a
      className="button quiet download"
      href={href}
      download={download}
      aria-label={label}
      title={label}
      onClick={start}
    >
      <FileIcon name={zip ? "zip" : "download"} />
    </a>
  );
}
