import { useId, useState } from "react";

import type { Platform } from "./api";
import { isBelow, shownPath, typedPath } from "./paths";
import { text } from "./text";
import { Choice, CopyButton, Done } from "./ui";

/** The templates the agent knows, by the names people know them. */
const TEMPLATES = {
  postgresql: "PostgreSQL",
  mariadb: "MariaDB / MySQL",
  sqlite: "SQLite",
  docker: "Docker",
} as const;
type Template = keyof typeof TEMPLATES;
const NAMES: readonly Template[] = ["postgresql", "mariadb", "sqlite", "docker"];

const WINDOWS_HOOKS = /\\data\\hooks\\?$/i;

/** The agent as it was installed; beside the folder of the scripts, where that says it. */
function agentOf(platform: Platform, hooksFolder: string): string {
  if (platform === "linux") return "/usr/local/bin/hangar-backup-agent";
  if (platform === "macos")
    return "'/Library/Application Support/Hangar Backup/hangar-backup-agent'";
  const base = WINDOWS_HOOKS.test(hooksFolder)
    ? hooksFolder.replace(WINDOWS_HOOKS, "")
    : "C:\\Program Files\\Hangar Backup";
  return `'${base.replaceAll("'", "''")}\\service\\hangar-backup-agent.exe'`;
}

export const templateCommand = (platform: Platform, hooksFolder: string, template: Template) =>
  `${platform === "windows" ? "&" : "sudo"} ${agentOf(platform, hooksFolder)} hook-template ${template}`;

/** Where the script before puts what it saves: beside the folder of the scripts. */
export function exportFolder(platform: Platform, hooksFolder: string, template: Template) {
  const hooks = typedPath(hooksFolder, platform);
  return `${hooks.slice(0, hooks.lastIndexOf("/"))}/export/${template}`;
}

/** Where PostgreSQL looks for the password when the agent runs as a service. */
const PASSWORD_FILE = {
  windows:
    "C:\\Windows\\System32\\config\\systemprofile\\AppData\\Roaming\\postgresql\\pgpass.conf",
  linux: "/root/.pgpass",
  macos: "/var/root/.pgpass",
} as const satisfies Record<Platform, string>;

/** What each script needs to know, and where that belongs. */
function ToFill({ template, platform }: { template: Template; platform: Platform }) {
  return (
    <>
      {text(`hooks.guide.fill.${template}`)}
      {template === "postgresql" && <pre className="command">{PASSWORD_FILE[platform]}</pre>}
      {template === "sqlite" && platform === "windows" && (
        <> {text("hooks.guide.fill.sqlite.windows")}</>
      )}
    </>
  );
}

interface HookGuideProps {
  platform: Platform;
  /** Where the scripts are on the device. */
  folder: string;
  names: string[];
  /** What the job backs up so far. */
  paths: string[];
  /** Adds a folder to that. */
  add: (path: string) => void;
  /** While it is open, the list is asked for again and again. */
  opened: (open: boolean) => void;
}

/** From nothing to a script that saves a database: what to do on the computer, step by step. */
export function HookGuide({ platform, folder, names, paths, add, opened }: HookGuideProps) {
  const id = useId();
  const [template, setTemplate] = useState<Template>("postgresql");
  const [before, setBefore] = useState<string[] | null>(null);
  const added = before === null ? [] : names.filter((name) => !before.includes(name));
  const extension = platform === "windows" ? "ps1" : "sh";
  // Containers keep their data in folders of their own; the others are written out first.
  const place = template === "docker" ? null : exportFolder(platform, folder, template);
  const command = templateCommand(platform, folder, template);
  return (
    <details
      className="hook-guide"
      onToggle={(event) => {
        const { open } = event.currentTarget;
        setBefore((known) => (open ? (known ?? names) : null));
        opened(open);
      }}
    >
      <summary>{text("hooks.guide")}</summary>
      <div className="hook-guide-parts">
        <p>{text("hooks.guide.why")}</p>
        <p id={id}>
          <strong>{text("hooks.guide.what")}</strong>
        </p>
        <div className="content-choices" role="radiogroup" aria-labelledby={id}>
          {NAMES.map((known) => (
            <Choice
              key={known}
              name="hook-template"
              checked={known === template}
              choose={() => {
                setTemplate(known);
              }}
              label={TEMPLATES[known]}
            />
          ))}
        </div>
        <ol>
          <li>
            {text(platform === "windows" ? "hooks.guide.run.windows" : "hooks.guide.run")}
            <pre className="command">{command}</pre>
            <CopyButton key={command} value={command} quiet />
          </li>
          <li>
            <ToFill template={template} platform={platform} />
          </li>
          <li>
            {text("hooks.guide.choose", {
              before: `${template}-before.${extension}`,
              after: `${template}-after.${extension}`,
            })}
          </li>
          {place === null ? (
            <li>{text("hooks.guide.containers")}</li>
          ) : (
            <li>
              {text("hooks.guide.export")}
              <pre className="command">{shownPath(place, platform)}</pre>
              <Added
                isIn={paths.some((path) => path === place || isBelow(place, path))}
                add={() => {
                  add(place);
                }}
              />
            </li>
          )}
        </ol>
        <p className="muted" role="status">
          {added.length === 0
            ? text("hooks.guide.waiting")
            : text("hooks.guide.new", { names: added.join(", ") })}
        </p>
      </div>
    </details>
  );
}

/** The button makes way for the news that it did what it says; the focus goes there with it. */
function Added({ isIn, add }: { isIn: boolean; add: () => void }) {
  const [pressed, setPressed] = useState(false);
  if (isIn) return <Done focused={pressed}>{text("hooks.guide.added")}</Done>;
  return (
    <button
      type="button"
      className="quiet"
      onClick={() => {
        setPressed(true);
        add();
      }}
    >
      {text("hooks.guide.add")}
    </button>
  );
}
