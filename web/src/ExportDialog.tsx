// Taking a backup along: a password, the file, and how it is opened again without a server.

import { useRef, useState, type SubmitEvent } from "react";

import { browserSystem } from "./AddDevice";
import type { Platform } from "./api";
import { LATEST_RELEASE } from "./disks";
import { loadOnce } from "./download";
import { FileIcon } from "./FileIcon";
import {
  exportAddress,
  MAX_EXPORT_PASSWORD_BYTES,
  MIN_EXPORT_PASSWORD_CHARS,
  openLine,
  orderExport,
  type ExportTicket,
} from "./exports";
import { lastName, plain, plainLines } from "./paths";
import { text } from "./text";
import { CopyButton, Dialog, Done, ErrorText, Field, Segments, useSending } from "./ui";

interface ExportDialogProps {
  snapshot: number;
  /** A folder; `null` is the whole backup. */
  path: string | null;
  close: () => void;
}

/** In a folder that is open: only this folder. */
export function ExportButton({ snapshot, path }: Omit<ExportDialogProps, "close">) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        type="button"
        className="quiet"
        title={path === null ? undefined : text("export.of", { name: plain(lastName(path)) })}
        onClick={() => {
          setOpen(true);
        }}
      >
        <FileIcon name="download" />
        {text("export")}
      </button>
      {open && (
        <ExportDialog
          snapshot={snapshot}
          path={path}
          close={() => {
            setOpen(false);
          }}
        />
      )}
    </>
  );
}

type Wrong = "short" | "long" | "differs" | null;

function problemOf(password: string, repeated: string): Wrong {
  if (Array.from(password).length < MIN_EXPORT_PASSWORD_CHARS) return "short";
  if (new TextEncoder().encode(password).length > MAX_EXPORT_PASSWORD_BYTES) return "long";
  return password === repeated ? null : "differs";
}

export function ExportDialog({ snapshot, path, close }: ExportDialogProps) {
  const [password, setPassword] = useState("");
  const [repeated, setRepeated] = useState("");
  const [wrong, setWrong] = useState<Wrong>(null);
  const [made, setMade] = useState<ExportTicket | null>(null);
  const first = useRef<HTMLInputElement>(null);
  const second = useRef<HTMLInputElement>(null);
  const form = useRef<HTMLFormElement>(null);
  const { sending, error, retryAfter, send } = useSending();
  if (made) return <HowToOpen name={made.name} close={close} />;

  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const found = problemOf(password, repeated);
    setWrong(found);
    if (found) {
      (found === "differs" ? second : first).current?.focus();
      return;
    }
    const answer = await send(() => orderExport(snapshot, path, password));
    if (!answer?.ok || !form.current) return;
    loadOnce(exportAddress(answer.value.ticket), answer.value.name, form.current);
    setPassword("");
    setRepeated("");
    setMade(answer.value);
  };
  return (
    <Dialog
      key="ask"
      title={path === null ? text("export") : text("export.of", { name: plain(lastName(path)) })}
      close={close}
    >
      <form ref={form} onSubmit={(event) => void submit(event)}>
        <p>{text("export.text")}</p>
        <Field
          ref={first}
          label={text("password.label")}
          hint={text("password.rule", { count: MIN_EXPORT_PASSWORD_CHARS })}
          problem={
            wrong === "short"
              ? text("password.short")
              : wrong === "long"
                ? text("error.password_length")
                : undefined
          }
          type="password"
          autoComplete="off"
          value={password}
          change={setPassword}
          required
          autoFocus
        />
        <Field
          ref={second}
          label={text("password.repeat")}
          problem={wrong === "differs" ? text("password.differs") : undefined}
          type="password"
          autoComplete="off"
          value={repeated}
          change={setRepeated}
          required
        />
        <p className="notice">{text("export.lost")}</p>
        <div role="alert">
          <ErrorText error={error} retryAfter={retryAfter} />
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" disabled={sending}>
            {text("download")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}

const SYSTEMS: readonly (readonly [Platform, string])[] = [
  ["windows", "Windows"],
  ["linux", "Linux"],
  ["macos", "macOS"],
];

function HowToOpen({ name, close }: { name: string; close: () => void }) {
  const [system, setSystem] = useState<Platform>(
    () => browserSystem(navigator.userAgent, navigator.maxTouchPoints) ?? "windows",
  );
  const line = openLine(system, name);
  return (
    <Dialog key="open" title={text("export.open")} close={close}>
      <Done>{text("export.started", { name: plain(name) })}</Done>
      <Segments
        label={text("device.system")}
        options={SYSTEMS}
        value={system}
        choose={setSystem}
        look="systems"
      />
      <p>
        {system === "windows"
          ? text("export.open.windows", { program: "PowerShell" })
          : text("export.open.terminal")}
      </p>
      <pre className="command">{plainLines(line)}</pre>
      <div className="actions at-start">
        <CopyButton key={system} value={line} quiet />
      </div>
      <p className="muted">
        {text("export.program")}{" "}
        <a href={LATEST_RELEASE} target="_blank" rel="noopener noreferrer">
          {text("export.program.get")}
        </a>
      </p>
      <p className="notice">{text("export.lost")}</p>
      <div className="actions">
        <button type="button" onClick={close}>
          {text("close")}
        </button>
      </div>
    </Dialog>
  );
}
