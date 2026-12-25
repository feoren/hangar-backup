import { useCallback, useEffect, useState } from "react";

import {
  fetchDevices,
  fetchDownloads,
  installer,
  invite,
  type Device,
  type Downloads,
  type Platform,
  type Target,
} from "./api";
import { isLocalHost } from "./address";
import { dateTime } from "./format";
import { navigate } from "./router";
import { language, text } from "./text";
import { CopyButton, Dialog, ErrorText, Waiting, useSending } from "./ui";
import { useLoaded } from "./useLoaded";

/** Names the computer itself, so no other one finds the server there. */
const isLocal = (invite: string) => isLocalHost(new URL(invite).hostname);

/** The order in which the systems are offered. */
const SYSTEMS: readonly Platform[] = ["windows", "linux", "macos"];

const names = new Intl.ListFormat(language, { type: "conjunction" });

/** The name the Windows setup is saved under. */
export const SETUP_FILE = "hangar-backup-setup.exe";

/** The system of this browser, when it says so plainly; tablets and phones are none of them. */
export function browserSystem(agent: string, touchPoints: number): Platform | null {
  if (/Android|iPhone|iPad|CrOS/.test(agent)) return null;
  if (agent.includes("Windows NT")) return "windows";
  // iPads ask for the pages of a Mac, but they have a touch screen.
  if (agent.includes("Macintosh")) return touchPoints > 1 ? null : "macos";
  if (agent.includes("Linux")) return "linux";
  return null;
}

// What a line for a shell may hold between double quotes without being read as something else.
const SAFE_INVITE = /^https:\/\/[A-Za-z0-9.:[\]-]+\/invite#[A-Za-z0-9.:/#[\]-]+$/;
const SAFE_PIN = /^sha256\/\/[A-Za-z0-9+/=]+$/;

/**
 * The line that fetches the agent and installs it with the invite on Linux or macOS, or `null`
 * when the invite or the pin holds anything a shell could read as more than text.
 */
export function installLine(
  system: "linux" | "macos",
  enrollment: string,
  pin: string | null,
): string | null {
  if (!SAFE_INVITE.test(enrollment) || (pin !== null && !SAFE_PIN.test(pin))) return null;
  const address = enrollment.slice(0, enrollment.indexOf("/invite#"));
  const check = pin === null ? "" : ` -k --pinnedpubkey "${pin}"`;
  const file = `${address}/downloads/hangar-backup-agent-${system}-$(uname -m | sed s/arm64/aarch64/)`;
  // A folder of its own: in a shared one another user could swap the file before sudo runs it.
  return (
    `cd "$(mktemp -d)"` +
    ` && curl -fsSL${check} -o hangar-backup-agent "${file}"` +
    ` && chmod +x hangar-backup-agent` +
    ` && echo "${enrollment}" | sudo ./hangar-backup-agent install -`
  );
}

/** Saves what the server sent under a name of our own, as if a link had been followed. */
function save(file: Blob, name: string) {
  const address = URL.createObjectURL(file);
  const link = document.createElement("a");
  link.href = address;
  link.download = name;
  document.body.append(link);
  link.click();
  link.remove();
  // Once the browser has taken it; some drop a download whose address is gone at once.
  setTimeout(() => {
    URL.revokeObjectURL(address);
  }, 1000);
}

interface AddDeviceProps {
  known: Device[];
  /** Takes the new one instead of offering its first job. */
  take?: (device: Device) => void;
  /** What comes next where it is taken; by default the move goes on. */
  next?: string;
  close: () => void;
  reload: () => Promise<void>;
}

/** Shows the invite and waits for the device that uses it. */
export function AddDevice({ known, take, next, close, reload }: AddDeviceProps) {
  const enrollment = useLoaded(invite, null);
  const downloads = useLoaded(fetchDownloads, null);
  const devices = useLoaded(fetchDevices, 2000);
  const [before] = useState(() => new Set(known.map((device) => device.id)));
  const added = devices.value?.find((device) => !before.has(device.id));

  const open = useCallback(
    (device: Device) => {
      close();
      if (take) take(device);
      else navigate(`/devices/${String(device.id)}/new-job`);
    },
    [close, take],
  );
  useEffect(() => {
    if (added) void reload();
  }, [added, reload]);

  const { value, error } = enrollment;
  // A server that cannot tell which programs it has offers none of them.
  const asked = downloads.value !== undefined || downloads.error !== null;
  const offered = downloads.value?.targets.length ? downloads.value : null;
  const command = value && `hangar-backup-agent install "${value.invite}"`;
  return (
    <Dialog title={text("device.add")} close={close} wide>
      {added ? (
        <>
          <div className="added" role="status">
            <svg viewBox="0 0 32 32" width="44" height="44" aria-hidden="true">
              <path d="M7 16.5 13 22.5 25 9.5" />
            </svg>
            <p>
              <strong>{text("device.added", { name: added.name })}</strong>
              <span className="muted">
                {next ?? text(take ? "move.added" : "device.added.next")}
              </span>
            </p>
          </div>
          <div className="actions">
            <button type="button" className="quiet" onClick={close}>
              {text("close")}
            </button>
            <button
              type="button"
              onClick={() => {
                open(added);
              }}
            >
              {text(take ? "move.go_on" : "job.new")}
            </button>
          </div>
        </>
      ) : (
        <>
          {value && command !== undefined && asked ? (
            <>
              {offered ? (
                <Setup invite={value.invite} downloads={offered} command={command} />
              ) : (
                <>
                  <p>{text("invite.run")}</p>
                  <pre className="command">{command}</pre>
                </>
              )}
              {isLocal(value.invite) && <p className="notice">{text("invite.local")}</p>}
              <p className="muted">
                {text("invite.expires", { when: dateTime(value.expiresAt * 1000) })}
              </p>
              <p role="status" className="muted waiting">
                <span className="pulse" aria-hidden="true" />
                {text("invite.waiting")}
              </p>
            </>
          ) : (
            <Waiting error={error} retry={enrollment.reload} />
          )}
          <div className="actions">
            <button type="button" className="quiet" onClick={close}>
              {text("close")}
            </button>
            {command !== undefined && asked && !offered && <CopyButton value={command} />}
          </div>
        </>
      )}
    </Dialog>
  );
}

interface SetupProps {
  invite: string;
  downloads: Downloads;
  /** The command for an agent fetched by hand. */
  command: string;
}

/** A download for every system the server has the agent of, this browser's one first. */
function Setup({ invite, downloads, command }: SetupProps) {
  const systems = SYSTEMS.filter((system) =>
    downloads.targets.some(({ platform }) => platform === system),
  );
  const missing = SYSTEMS.filter((system) => !systems.includes(system));
  const [chosen, choose] = useState(() =>
    browserSystem(navigator.userAgent, navigator.maxTouchPoints),
  );
  const system = chosen !== null && systems.includes(chosen) ? chosen : systems[0];
  // Every target names one of the systems, so there is at least one.
  if (system === undefined) return null;
  const arches = downloads.targets.filter(({ platform }) => platform === system);
  const line = system === "windows" ? null : installLine(system, invite, downloads.pin);
  return (
    <div className="setup">
      <p>{text("install.intro")}</p>
      {/* Named also when it is the only one, so nobody takes it for the system they have. */}
      <div className="segments systems" role="group" aria-label={text("device.system")}>
        {systems.map((one) => (
          <button
            key={one}
            type="button"
            aria-pressed={one === system}
            onClick={() => {
              choose(one);
            }}
          >
            {text(`system.${one}`)}
          </button>
        ))}
      </div>
      {system === "windows" ? (
        <WindowsSetup invite={invite} targets={arches} />
      ) : (
        line !== null && <ShellSetup line={line} arches={arches} />
      )}
      {missing.length > 0 && (
        <p className="muted">
          {text("install.missing", {
            systems: names.format(missing.map((one) => text(`system.${one}`))),
          })}
        </p>
      )}
      {system !== "windows" && line === null ? (
        <Manual command={command} />
      ) : (
        <details className="manual">
          <summary>{text("install.manual")}</summary>
          <Manual command={command} />
        </details>
      )}
    </div>
  );
}

/** The command for an agent fetched by hand, on any system. */
function Manual({ command }: { command: string }) {
  return (
    <div className="by-hand">
      <p>{text("invite.run")}</p>
      <pre className="command">{command}</pre>
      <CopyButton value={command} />
    </div>
  );
}

/** x86_64 first: most computers have one, and ARM ones with Windows run its programs too. */
const byArch = (targets: Target[]) =>
  [...targets].sort((one, other) => (one.arch === "x86_64" ? -1 : other.arch === "x86_64" ? 1 : 0));

function WindowsSetup({ invite, targets }: { invite: string; targets: Target[] }) {
  const { sending, error, send } = useSending();
  const [saved, setSaved] = useState(false);
  const [main, second] = byArch(targets);
  const download = async (target: Target) => {
    setSaved(false);
    const answer = await send(() => installer(target, invite));
    if (!answer?.ok) return;
    save(answer.value, SETUP_FILE);
    setSaved(true);
  };
  if (main === undefined) return null;
  return (
    <>
      <div className="download">
        <button type="button" disabled={sending} onClick={() => void download(main)}>
          {text(sending ? "install.downloading" : "install.download")}
        </button>
        {second !== undefined && (
          <button
            type="button"
            className="quiet"
            disabled={sending}
            onClick={() => void download(second)}
          >
            {text("install.arm")}
          </button>
        )}
      </div>
      <div role="status">
        {saved && <p className="muted">{text("install.saved", { file: SETUP_FILE })}</p>}
      </div>
      <div role="alert">
        <ErrorText error={error} />
      </div>
      <ol className="steps">
        <li>{text("install.browser")}</li>
        <li>{text("install.open")}</li>
        <li>{text("install.smartscreen")}</li>
      </ol>
    </>
  );
}

function ShellSetup({ line, arches }: { line: string; arches: Target[] }) {
  const [only] = arches.length === 1 ? arches : [];
  return (
    <>
      <p>{text("install.line")}</p>
      <pre className="command">{line}</pre>
      {only && <p className="muted">{text(`install.only.${only.arch}`)}</p>}
      <div className="actions">
        <CopyButton value={line} />
      </div>
    </>
  );
}
