// The quick way to anything by its name: pages, computers, jobs, starting a backup and looking for
// a file. Opened by a button in the menu or by Ctrl+K, on a Mac by Cmd+K.

import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";

import {
  fetchDevices,
  fetchJobs,
  fetchOverview,
  runJob,
  type Answer,
  type Device,
  type Job,
  type Overview,
} from "./api";
import { FileIcon } from "./FileIcon";
import type { MessageKey } from "./i18n";
import { Icon, type IconName } from "./Icon";
import { useRights, type Rights } from "./rights";
import { coverAddress, findAddress, navigate, parseRoute, settingsAddress } from "./router";
import { cardAddress, cardsOn, tabsFor } from "./settingsCards";
import { language, simple, text } from "./text";
import { Dialog, ErrorText, useSending } from "./ui";
import { useLoaded } from "./useLoaded";
import { MAX_SEARCH_CHARS } from "./wire";

const IS_MAC = /Mac|iPhone|iPad/.test(navigator.userAgent);
const KEYS = IS_MAC ? "⌘K" : language === "de" ? "Strg+K" : "Ctrl+K";

/** Calls `open` for the keys, unless another dialog waits for an answer first. */
export function useQuickKey(open: () => void) {
  useEffect(() => {
    const pressed = (event: globalThis.KeyboardEvent) => {
      const held = IS_MAC ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
      if (!held || event.altKey || event.shiftKey || event.key.toLowerCase() !== "k") return;
      // Otherwise the browser takes them for its own search.
      event.preventDefault();
      if (document.querySelector("dialog[open]") === null) open();
    };
    document.addEventListener("keydown", pressed);
    return () => {
      document.removeEventListener("keydown", pressed);
    };
  }, [open]);
}

export function QuickButton({ open, folded }: { open: () => void; folded: boolean }) {
  return (
    <button
      type="button"
      className="plain quick-open"
      aria-haspopup="dialog"
      aria-keyshortcuts={IS_MAC ? "Meta+K" : "Control+K"}
      title={folded ? `${text("quick")} (${KEYS})` : undefined}
      onClick={open}
    >
      <FileIcon name="search" />
      <span className="label">{text("quick")}</span>
      <kbd className="label" aria-hidden="true">
        {KEYS}
      </kbd>
    </button>
  );
}

interface Entry {
  icon: IconName | "search";
  label: string;
  /** What tells two of the same name apart. */
  detail?: string | undefined;
  /** Where it leads, or the job whose backup it starts. */
  does: { to: string } | { start: Job; hasBackup: boolean };
}

interface Group {
  name: string;
  entries: Entry[];
}

const PAGES: { to: string; icon: IconName; name: MessageKey }[] = [
  { to: "/", icon: "overview", name: "nav.overview" },
  { to: "/search", icon: "file", name: "nav.files" },
  { to: "/runs", icon: "runs", name: "nav.runs" },
  { to: "/statistics", icon: "statistics", name: "statistics" },
  { to: "/activity", icon: "versions", name: "activity" },
  { to: "/emergency", icon: "warning", name: "emergency" },
  { to: "/drill", icon: "check", name: "drill" },
];

interface Known {
  devices: Device[];
  jobs: Job[];
  overview: Overview;
}

async function fetchKnown(): Promise<Answer<Known>> {
  const [devices, jobs, overview] = await Promise.all([
    fetchDevices(),
    fetchJobs(),
    fetchOverview(),
  ]);
  if (!devices.ok) return devices;
  if (!jobs.ok) return jobs;
  if (!overview.ok) return overview;
  return {
    ok: true,
    value: { devices: devices.value, jobs: jobs.value, overview: overview.value },
  };
}

/** Whether every word somebody typed is in it. */
const fits = ({ label, detail = "" }: Entry, words: string[]) => {
  const said = simple(`${label} ${detail}`);
  return words.every((word) => said.includes(word));
};

/** The tabs of the settings, and once somebody types also each card on them. */
const settingsFor = (rights: Rights, withCards: boolean): Entry[] =>
  tabsFor(rights).flatMap(({ tab, title, icon }) => [
    { icon, label: text(title), does: { to: settingsAddress(tab) } },
    ...(withCards ? cardsOn(tab) : [])
      .filter((card) => text(card.title) !== text(title))
      .map(({ id, title: name }) => ({
        icon,
        label: text(name),
        detail: text(title),
        does: { to: cardAddress(id) },
      })),
  ]);

/** Everything whoever is signed in may do, in the order it is shown. */
export function groupsFor(typed: string, rights: Rights, known: Known | undefined): Group[] {
  const wanted = typed.trim();
  const words = simple(wanted).split(/\s+/).filter(Boolean);
  const { devices = [], jobs = [], overview } = known ?? {};
  const deviceOf = (job: Job) => devices.find(({ id }) => id === job.deviceId);
  const isBusy = (job: Job) =>
    [...(overview?.running ?? []), ...(overview?.waiting ?? [])].some(
      ({ jobId }) => jobId === job.id,
    );
  // Only what would begin: not on a computer that is gone or paused, nor twice at once.
  const canStart = (job: Job) => {
    const device = deviceOf(job);
    return (
      device !== undefined &&
      !device.detached &&
      device.pause === null &&
      job.held !== "restoring" &&
      !isBusy(job)
    );
  };
  const groups: Group[] = [
    {
      name: text("quick.pages"),
      entries: PAGES.filter(({ to }) => rights.opens(parseRoute(to).page)).map(
        ({ to, icon, name }) => ({ icon, label: text(name), does: { to } }),
      ),
    },
    {
      name: text("devices"),
      entries: devices.flatMap((device): Entry[] => [
        { icon: "computer", label: device.name, does: { to: `/devices/${String(device.id)}` } },
        // Only for whoever looks for it: it would double the list.
        ...(rights.manage && words.length > 0 && device.canMeasure && !device.detached
          ? [
              {
                icon: "check" as const,
                label: text("cover"),
                detail: device.name,
                does: { to: coverAddress(device.id) },
              },
            ]
          : []),
      ]),
    },
    {
      name: text("jobs"),
      entries: jobs.map((job) => ({
        icon: "folder",
        label: job.name,
        detail: deviceOf(job)?.name,
        does: { to: `/jobs/${String(job.id)}` },
      })),
    },
    {
      name: text("run.start"),
      entries: rights.manage
        ? jobs.filter(canStart).map((job) => ({
            icon: "update",
            label: text("quick.start", { job: job.name }),
            detail: deviceOf(job)?.name,
            does: {
              start: job,
              hasBackup: overview?.latest.some(({ jobId }) => jobId === job.id) === true,
            },
          }))
        : [],
    },
    {
      name: text("nav.settings"),
      entries: settingsFor(rights, words.length > 0),
    },
  ];
  const found = groups.map(({ name, entries }) => ({
    name,
    // The name of the group finds all of it: "settings", "back up".
    entries: entries.filter((entry) =>
      fits({ ...entry, detail: `${entry.detail ?? ""} ${name}` }, words),
    ),
  }));
  if (wanted !== "") {
    found.push({
      name: text("search"),
      entries: [
        {
          icon: "search",
          label: text("quick.files", { query: wanted }),
          does: { to: findAddress(wanted) },
        },
      ],
    });
  }
  return found.filter(({ entries }) => entries.length > 0);
}

export function QuickSearch({ close }: { close: () => void }) {
  const rights = useRights();
  const { value: known, error } = useLoaded(fetchKnown, null);
  const [typed, setTyped] = useState("");
  const [at, setAt] = useState(0);
  const { sending, error: refused, send } = useSending();
  const id = useId();
  const list = useRef<HTMLDivElement>(null);
  const groups = groupsFor(typed, rights, known);
  const entries = groups.flatMap((group) => group.entries);
  // What was loaded meanwhile may have made the list longer, never the choice invalid.
  const active = Math.min(at, entries.length - 1);
  const optionId = (index: number) => `${id}-${String(index)}`;

  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [active, typed]);

  const choose = async ({ does }: Entry) => {
    if ("to" in does) {
      close();
      navigate(does.to);
      return;
    }
    const { start: job, hasBackup } = does;
    const kind = hasBackup && !job.image ? job.method : "full";
    const answer = await send(() => runJob(job.id, kind));
    if (!answer?.ok) return;
    close();
    // The page of the job says what the order waits for and how it goes on.
    navigate(`/jobs/${String(job.id)}`);
  };

  const pressed = (event: KeyboardEvent) => {
    // Enter ends a word that is still being put together, as in Japanese.
    if (event.nativeEvent.isComposing) return;
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (step !== undefined) {
      event.preventDefault();
      setAt((active + step + entries.length) % entries.length);
    } else if (event.key === "Enter") {
      event.preventDefault();
      const entry = entries[active];
      if (entry) void choose(entry);
    }
  };

  return (
    <Dialog title={text("quick")} close={close} wide>
      <div className="quick">
        <div className="search">
          <FileIcon name="search" size={18} />
          <input
            type="text"
            role="combobox"
            aria-label={text("quick")}
            aria-expanded="true"
            aria-controls={`${id}-list`}
            aria-autocomplete="list"
            aria-activedescendant={entries.length > 0 ? optionId(active) : undefined}
            placeholder={text("quick.hint")}
            value={typed}
            maxLength={MAX_SEARCH_CHARS}
            autoComplete="off"
            autoCapitalize="none"
            spellCheck={false}
            enterKeyHint="go"
            onKeyDown={pressed}
            onChange={(event) => {
              setTyped(event.target.value);
              setAt(0);
            }}
          />
        </div>
        <div role="alert">
          <ErrorText error={refused ?? error} />
        </div>
        <div
          ref={list}
          id={`${id}-list`}
          className="quick-list"
          role="listbox"
          aria-label={text("quick")}
        >
          {groups.map((group) => (
            <div key={group.name} role="group" aria-label={group.name}>
              <div className="quick-group" aria-hidden="true">
                {group.name}
              </div>
              {group.entries.map((entry) => {
                const own = entries.indexOf(entry);
                return (
                  <div
                    key={
                      "to" in entry.does ? entry.does.to : `start ${String(entry.does.start.id)}`
                    }
                    id={optionId(own)}
                    role="option"
                    aria-selected={own === active}
                    aria-disabled={sending || undefined}
                    className="quick-entry"
                    // The field keeps the focus, so typing goes on.
                    onPointerDown={(event) => {
                      event.preventDefault();
                    }}
                    onPointerMove={() => {
                      if (own !== active) setAt(own);
                    }}
                    onClick={() => void choose(entry)}
                  >
                    {entry.icon === "search" ? (
                      <FileIcon name="search" size={18} />
                    ) : (
                      <Icon name={entry.icon} />
                    )}
                    <span>{entry.label}</span>
                    {entry.detail !== undefined && <small>{entry.detail}</small>}
                  </div>
                );
              })}
            </div>
          ))}
        </div>
        <button type="button" className="quiet" onClick={close}>
          {text("close")}
        </button>
      </div>
    </Dialog>
  );
}
