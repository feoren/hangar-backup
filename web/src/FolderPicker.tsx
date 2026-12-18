// Looks into the folders of a device, live.

import { useCallback, useState, type SubmitEvent } from "react";

import { browse, type Device } from "./api";
import { bytes } from "./format";
import { Icon } from "./Icon";
import { isBelow, lastName, shownPath, typedPath, wayTo } from "./paths";
import { text } from "./text";
import { Dialog, useLostFocus, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

interface FolderPickerProps {
  device: Device;
  title: string;
  /** Several files and folders, or the one folder that is open. */
  several: boolean;
  chosen: string[];
  done: (paths: string[]) => void;
  close: () => void;
}

export function FolderPicker({ device, title, several, chosen, done, close }: FolderPickerProps) {
  const [at, setAt] = useState<string | null>(several ? null : (chosen[0] ?? null));
  const [picked, setPicked] = useState(several ? chosen : []);
  const [typed, setTyped] = useState("");
  const { platform } = device;
  const path = typedPath(typed, platform);

  const go = (event: SubmitEvent) => {
    event.preventDefault();
    setAt(path === "" ? null : path);
    setTyped("");
  };
  const drop = (path: string) => {
    setPicked((before) => before.filter((other) => other !== path));
  };
  const take = (path: string) => {
    setPicked((before) =>
      before.some((other) => other === path || isBelow(path, other))
        ? before
        : // What is in a chosen folder is chosen with it.
          [...before.filter((other) => !isBelow(other, path)), path],
    );
  };
  // For what no list shows: a whole share, or a file in a folder with too many.
  const takeTyped = () => {
    take(path);
    setTyped("");
  };

  return (
    <Dialog title={title} close={close} wide>
      <p className="muted picker-hint">{text(several ? "picker.hint" : "picker.hint.folder")}</p>
      <nav aria-label={text("picker.way")} className="way">
        <button
          type="button"
          className="link"
          onClick={() => {
            setAt(null);
          }}
        >
          {device.name}
        </button>
        {(at === null ? [] : wayTo(at)).map((path) => (
          <button
            key={path}
            type="button"
            className="link"
            aria-current={path === at ? "location" : undefined}
            onClick={() => {
              setAt(path);
            }}
          >
            {shownPath(lastName(path), platform)}
          </button>
        ))}
      </nav>
      <Listing
        key={at ?? ""}
        device={device}
        at={at}
        open={setAt}
        picked={several ? picked : null}
        take={take}
        drop={drop}
      />
      <details className="by-path">
        <summary>{text("picker.type.open")}</summary>
        <form className="inline" onSubmit={go}>
          <input
            aria-label={text("picker.type")}
            placeholder={platform === "windows" ? "C:\\Users" : "/home"}
            autoComplete="off"
            spellCheck={false}
            value={typed}
            onChange={(event) => {
              setTyped(event.target.value);
            }}
          />
          <button type="submit" className="quiet">
            {text("picker.go")}
          </button>
          {several && (
            <button type="button" className="quiet" disabled={path === ""} onClick={takeTyped}>
              {text("picker.add")}
            </button>
          )}
        </form>
      </details>
      {picked.length > 0 && (
        <ul className="paths chosen" aria-label={text("choice")}>
          {picked.map((path) => (
            <li key={path}>
              <code>{shownPath(path, platform)}</code>
              <button
                type="button"
                className="quiet"
                aria-label={text("job.paths.drop", { path: shownPath(path, platform) })}
                onClick={() => {
                  drop(path);
                }}
              >
                {text("remove")}
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="actions">
        <button type="button" className="quiet" onClick={close}>
          {text("cancel")}
        </button>
        <button
          type="button"
          disabled={several ? picked.length === 0 : at === null}
          onClick={() => {
            done(several ? picked : at === null ? [] : [at]);
          }}
        >
          {several ? text("picker.take", { count: String(picked.length) }) : text("picker.this")}
        </button>
      </div>
    </Dialog>
  );
}

interface ListingProps {
  device: Device;
  at: string | null;
  open: (path: string) => void;
  /** `null` when only folders are looked for. */
  picked: string[] | null;
  take: (path: string) => void;
  drop: (path: string) => void;
}

function Listing({ device, at, open, picked, take, drop }: ListingProps) {
  const load = useCallback(() => browse(device.id, at), [device.id, at]);
  const { value, error, reload } = useLoaded(load, null);
  const part = useLostFocus<HTMLDivElement>(value !== undefined);
  if (!value) {
    return (
      <div className="listing">
        <Waiting error={error} retry={reload} />
      </div>
    );
  }
  const entries = picked ? value.entries : value.entries.filter((entry) => entry.isFolder);
  return (
    <div
      ref={part}
      tabIndex={-1}
      role="group"
      aria-label={at === null ? device.name : shownPath(at, device.platform)}
      className="listing"
    >
      {entries.length === 0 && <p className="muted">{text("folder.empty")}</p>}
      <ul>
        {entries.map((entry) => {
          const name = shownPath(entry.name, device.platform);
          const covered = picked?.some((path) => isBelow(entry.path, path)) ?? false;
          return (
            <li key={entry.path}>
              {picked && (
                <label className="pick">
                  <input
                    type="checkbox"
                    aria-label={text("choose", { name })}
                    checked={covered || picked.includes(entry.path)}
                    disabled={covered}
                    onChange={(event) => {
                      (event.target.checked ? take : drop)(entry.path);
                    }}
                  />
                </label>
              )}
              {entry.isFolder ? (
                <button
                  type="button"
                  className="entry"
                  onClick={() => {
                    open(entry.path);
                  }}
                >
                  <Icon name="folder" />
                  <span>{name}</span>
                </button>
              ) : (
                <span className="entry">
                  <Icon name="file" />
                  <span>{name}</span>
                </span>
              )}
              {entry.size !== null && <small>{bytes(entry.size)}</small>}
            </li>
          );
        })}
      </ul>
      {value.more && <p className="notice">{text("picker.more")}</p>}
    </div>
  );
}
