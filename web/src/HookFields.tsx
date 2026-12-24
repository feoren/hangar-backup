import { useCallback, useId, useState } from "react";

import { fetchHooks, type Hooks, type Platform } from "./api";
import { HookGuide } from "./HookGuide";
import { plain } from "./paths";
import { text } from "./text";
import { Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

export const NO_HOOKS: Hooks = { before: null, after: null };

const REFRESH_MS = 5_000;

interface HookFieldsProps {
  deviceId: number;
  platform: Platform;
  /** What the job backs up so far. */
  paths: string[];
  /** Adds a folder to that. */
  add: (path: string) => void;
  hooks: Hooks;
  change: (hooks: Hooks) => void;
}

/** Which of the scripts on the device run around a backup. Only names are chosen: what they do is
 * decided by whoever may write into the folder on the device. */
export function HookFields({ deviceId, platform, paths, add, hooks, change }: HookFieldsProps) {
  // While somebody follows the guide, a new script shows up by itself.
  const [guided, setGuided] = useState(false);
  const load = useCallback(() => fetchHooks(deviceId), [deviceId]);
  const { value, error, reload } = useLoaded(load, guided ? REFRESH_MS : null);
  const names = value?.names ?? [];
  return (
    <fieldset className="hooks">
      <legend>{text("hooks")}</legend>
      <small>{text("hooks.hint")}</small>
      {!value && <Waiting error={error} retry={reload} />}
      {value && (
        <p className="muted">
          {text(names.length === 0 ? "hooks.none" : "hooks.folder")}{" "}
          <code>{plain(value.folder)}</code>
        </p>
      )}
      {(names.length > 0 || hooks.before !== null || hooks.after !== null) && (
        <div className="hook-choices">
          <Script
            label={text("hooks.before")}
            hint={text("hooks.before.hint")}
            names={names}
            chosen={hooks.before}
            choose={(before) => {
              change({ ...hooks, before });
            }}
          />
          <Script
            label={text("hooks.after")}
            hint={text("hooks.after.hint")}
            names={names}
            chosen={hooks.after}
            choose={(after) => {
              change({ ...hooks, after });
            }}
          />
        </div>
      )}
      {value && (
        <HookGuide
          platform={platform}
          folder={value.folder}
          names={names}
          paths={paths}
          add={add}
          opened={setGuided}
        />
      )}
    </fieldset>
  );
}

interface ScriptProps {
  label: string;
  hint: string;
  names: string[];
  chosen: string | null;
  choose: (name: string | null) => void;
}

function Script({ label, hint, names, chosen, choose }: ScriptProps) {
  const id = useId();
  // One that is gone from the folder stays visible, so nobody loses it unseen.
  const all = chosen === null || names.includes(chosen) ? names : [chosen, ...names];
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      <select
        id={id}
        value={chosen ?? ""}
        aria-describedby={`${id}-hint`}
        onChange={(event) => {
          choose(event.target.value === "" ? null : event.target.value);
        }}
      >
        <option value="">{text("hooks.nothing")}</option>
        {all.map((name) => (
          <option key={name} value={name}>
            {name}
          </option>
        ))}
      </select>
      <small id={`${id}-hint`}>{hint}</small>
    </div>
  );
}

/** On the page of a job. */
export function HooksText({ hooks }: { hooks: Hooks }) {
  return (
    <dl className="facts">
      {hooks.before !== null && (
        <div>
          <dt>{text("hooks.before")}</dt>
          <dd>
            <code>{hooks.before}</code>
          </dd>
        </div>
      )}
      {hooks.after !== null && (
        <div>
          <dt>{text("hooks.after")}</dt>
          <dd>
            <code>{hooks.after}</code>
          </dd>
        </div>
      )}
    </dl>
  );
}
