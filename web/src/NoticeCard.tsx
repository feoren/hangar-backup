import { useId, useRef, useState, type ReactNode, type SubmitEvent } from "react";

import type { Answer, ErrorCode } from "./api";
import { count } from "./format";
import { Icon, type IconName } from "./Icon";
import { useConfirming } from "./Identify";
import { LONG_DAYS } from "./Schedule";
import { language, text } from "./text";
import {
  Confirm,
  Dialog,
  Done,
  ErrorText,
  Field,
  Segments,
  Toggle,
  useSending,
  Waiting,
} from "./ui";
import { useLoaded } from "./useLoaded";
import {
  fetchNotices,
  MAX_CHANNELS,
  NOTICE_EVENTS,
  saveNotices,
  SECRET_KEPT,
  testNotices,
  testWeekly,
  weeklyAt,
  type MailChannel,
  type NoticeChannel,
  type NoticeEvent,
  type NoticeSettings,
  type NtfyChannel,
  type WebhookChannel,
  type WeeklyReport,
} from "./watch";

const SIGNS: Record<NoticeChannel["type"], IconName> = {
  mail: "mail",
  ntfy: "phone",
  webhook: "link",
};

/** Where a channel leads, as short as it still says something. */
function goal(channel: NoticeChannel): string {
  switch (channel.type) {
    case "mail":
      return channel.to.join(", ");
    case "ntfy":
      return channel.topic;
    case "webhook":
      return channel.url;
  }
}

export function NoticeCard() {
  const { value, error, reload } = useLoaded(fetchNotices, null);
  if (error === "not_found") return null;
  return (
    <section className="settings card" aria-labelledby="notices">
      <h3 id="notices">
        <Icon name="bell" />
        {text("notices")}
      </h3>
      <p>{text("notices.text")}</p>
      {value ? <NoticeForm start={value} /> : <Waiting error={error} retry={reload} />}
    </section>
  );
}

/** Where something was changed, so its outcome shows right there. */
type Part = "channels" | "events" | "weekly";

/** Keeps every change at once: nothing waits for a button somebody may overlook. */
function useNotices(start: NoticeSettings) {
  const { confirming, question } = useConfirming();
  const [known, setKnown] = useState(start);
  /** As chosen, while the server has not taken it yet. */
  const [chosen, setChosen] = useState<NoticeSettings | null>(null);
  const waiting = useRef<NoticeSettings | null>(null);
  const working = useRef<Promise<Answer<unknown> | null> | null>(null);

  // One request at a time: what is chosen meanwhile goes along with the next one.
  const work = async (): Promise<Answer<unknown> | null> => {
    let answer: Answer<unknown> | null = { ok: true, value: undefined };
    while (answer?.ok && waiting.current) {
      const next = waiting.current;
      waiting.current = null;
      answer = await confirming((identity) => saveNotices(next, identity));
      if (answer?.ok) setKnown(next);
    }
    // Read again, as the server hands out no password and shortens addresses with a secret.
    const stored = await fetchNotices();
    if (stored.ok && !waiting.current) setKnown(stored.value);
    if (answer?.ok && waiting.current) return work();
    waiting.current = null;
    working.current = null;
    setChosen(null);
    return answer;
  };
  const save = (next: NoticeSettings) => {
    waiting.current = { ...next, language };
    setChosen(waiting.current);
    working.current ??= work();
    return working.current;
  };
  return { shown: chosen ?? known, saving: chosen !== null, save, confirming, question };
}

/** A channel as it was when its dialog opened. The list changes behind it while it is saved, and
 * after an error it may be another one altogether. */
interface Picked {
  channel: NoticeChannel;
  at: number;
}

/** All of a channel but its secret, which the server never shows as it was typed. */
const plainOf = (channel: NoticeChannel) =>
  JSON.stringify({ ...channel, password: undefined, token: undefined });

/** Where the picked channel stands now, or -1 when it is gone. */
function placeOf({ channel, at }: Picked, channels: NoticeChannel[]): number {
  const own = plainOf(channel);
  const there = channels[at];
  if (there && plainOf(there) === own) return at;
  return channels.findIndex((one) => plainOf(one) === own);
}

const GONE: Answer<unknown> = { ok: false, error: "not_found" };

const DAYS = [1, 2, 3, 5, 7, 14, 30];

function NoticeForm({ start }: { start: NoticeSettings }) {
  const { shown, saving, save, confirming, question } = useNotices(start);
  const { channels, events } = shown;
  const [editing, setEditing] = useState<Picked | "new" | null>(null);
  const [removing, setRemoving] = useState<Picked | null>(null);
  const [tested, setTested] = useState<(string | null)[] | null>(null);
  const [news, setNews] = useState<{ part: Part; error: ErrorCode | null } | null>(null);
  const { sending, error, send } = useSending();
  const change = async (part: Part, next: NoticeSettings) => {
    setTested(null);
    setNews(null);
    const answer = await save(next);
    // The dialogs tell their errors themselves.
    // Whoever does not show who they are leaves everything as it was.
    if (answer && (answer.ok || part !== "channels"))
      setNews({ part, error: answer.ok ? null : answer.error });
    return answer;
  };
  const put = async (channel: NoticeChannel, picked: Picked | "new") => {
    const at = picked === "new" ? channels.length : placeOf(picked, channels);
    if (at === -1) return GONE;
    return change("channels", {
      ...shown,
      channels: [...channels.slice(0, at), channel, ...channels.slice(at + 1)],
      // Whoever wants to be told at all wants to know what goes wrong.
      events: channels.length === 0 && events.length === 0 ? [...NOTICE_EVENTS] : events,
    });
  };
  const remove = async (picked: Picked) => {
    const at = placeOf(picked, channels);
    if (at === -1) return GONE;
    return change("channels", { ...shown, channels: channels.filter((_, other) => other !== at) });
  };
  const test = async () => {
    setTested(null);
    setNews(null);
    // The saved channels may have changed elsewhere: one that is new to the server needs the password.
    const answer = await send(() =>
      confirming((identity) => testNotices({ ...shown, language }, identity)),
    );
    if (answer?.ok) setTested(answer.value);
  };
  return (
    <>
      {channels.length > 0 && (
        <ul className="channels" aria-label={text("notices.channels")}>
          {channels.map((channel, at) => (
            <li key={`${channel.type} ${goal(channel)} ${String(at)}`}>
              <Icon name={SIGNS[channel.type]} />
              <span className="channel-name">
                <strong>{text(`notices.${channel.type}`)}</strong>
                <small>{goal(channel)}</small>
                {tested && <TestResult error={tested[at] ?? null} />}
              </span>
              <button
                type="button"
                className="quiet"
                aria-label={`${text("edit")}: ${goal(channel)}`}
                onClick={() => {
                  setEditing({ channel, at });
                }}
              >
                {text("edit")}
              </button>
              <button
                type="button"
                className="plain"
                aria-label={`${text("remove")}: ${goal(channel)}`}
                title={text("remove")}
                onClick={() => {
                  setNews(null);
                  setRemoving({ channel, at });
                }}
              >
                <Icon name="remove" />
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="actions at-start">
        <button
          type="button"
          className="quiet"
          disabled={channels.length >= MAX_CHANNELS}
          onClick={() => {
            setEditing("new");
          }}
        >
          <Icon name="plus" />
          {text("notices.add")}
        </button>
        <button
          type="button"
          className="quiet"
          disabled={sending || saving || channels.length === 0}
          onClick={() => void test()}
        >
          {text("notices.test")}
        </button>
        {news?.part === "channels" && editing === null && removing === null && (
          <Done focused>{text("saved")}</Done>
        )}
      </div>
      <div role="alert">
        <ErrorText error={error} />
      </div>
      <fieldset className="events" disabled={channels.length === 0}>
        <legend>{text("notices.when")}</legend>
        {GROUPS.map((group) => (
          <EventGroup
            key={group}
            group={group}
            events={events}
            change={(some, on) =>
              void change("events", {
                ...shown,
                events: NOTICE_EVENTS.filter((e) => (some.includes(e) ? on : events.includes(e))),
              })
            }
            overdue={shown.overdueDays}
            setOverdue={(overdueDays) => void change("events", { ...shown, overdueDays })}
          />
        ))}
      </fieldset>
      {news?.part === "events" && (
        <div role={news.error ? "alert" : undefined}>
          {news.error ? <ErrorText error={news.error} /> : <Done>{text("saved")}</Done>}
        </div>
      )}
      <Weekly
        report={shown.weekly}
        change={(weekly) => void change("weekly", { ...shown, weekly })}
        disabled={channels.length === 0}
        saving={saving}
        begin={() => {
          setNews(null);
          setTested(null);
        }}
        tested={setTested}
      >
        {news?.part === "weekly" && (
          <div role={news.error ? "alert" : undefined}>
            {news.error ? <ErrorText error={news.error} /> : <Done>{text("saved")}</Done>}
          </div>
        )}
      </Weekly>
      {editing !== null && (
        <Channel
          start={editing === "new" ? null : editing.channel}
          close={() => {
            setEditing(null);
          }}
          save={(channel) => put(channel, editing)}
        />
      )}
      {removing && (
        <Confirm
          title={`${text("remove")}: ${text(`notices.${removing.channel.type}`)}`}
          action={text("remove")}
          request={() => remove(removing)}
          done={() => {
            setRemoving(null);
          }}
          close={() => {
            setRemoving(null);
          }}
        >
          {text("notices.remove.text", { goal: goal(removing.channel) })}
        </Confirm>
      )}
      {question}
    </>
  );
}

/** As most weeks begin. */
const MONDAY_MORNING = { weekday: 1, hour: 8 };
const HOURS = Array.from({ length: 24 }, (_, hour) => hour);
const hourName = new Intl.DateTimeFormat(language, { timeStyle: "short", timeZone: "UTC" });

interface WeeklyProps {
  report: WeeklyReport | null;
  change: (report: WeeklyReport | null) => void;
  /** Without a channel there is nowhere to send it. */
  disabled: boolean;
  saving: boolean;
  begin: () => void;
  /** How it went, channel by channel. */
  tested: (errors: (string | null)[]) => void;
  children: ReactNode;
}

/** The report of the week: on or off, when, and one right now to see what it looks like. */
function Weekly({ report, change, disabled, saving, begin, tested, children }: WeeklyProps) {
  const id = useId();
  const { sending, error, send } = useSending();
  const [sent, setSent] = useState<"all" | "some" | null>(null);
  const offsetMinutes = -new Date().getTimezoneOffset();
  const at = report && weeklyAt(report, offsetMinutes);
  const choose = (next: WeeklyReport | null) => {
    setSent(null);
    change(next);
  };
  const test = async () => {
    begin();
    setSent(null);
    const answer = await send(testWeekly);
    if (!answer?.ok) return;
    tested(answer.value);
    setSent(answer.value.every((one) => one === null) ? "all" : "some");
  };
  return (
    <fieldset className="events weekly" disabled={disabled}>
      <legend>{text("weekly")}</legend>
      <Toggle
        label={text("weekly.on")}
        hint={text("weekly.hint")}
        checked={at !== null}
        change={(on) => {
          choose(on ? { ...MONDAY_MORNING, offsetMinutes } : null);
        }}
      />
      {at && (
        <div className="indented weekly-when">
          <div className="field">
            <label htmlFor={`${id}-day`}>{text("weekly.day")}</label>
            <select
              id={`${id}-day`}
              value={at.weekday}
              onChange={(event) => {
                choose({ ...at, weekday: Number(event.target.value) });
              }}
            >
              {LONG_DAYS.map((name, day) => (
                <option key={name} value={day + 1}>
                  {name}
                </option>
              ))}
            </select>
          </div>
          <div className="field">
            <label htmlFor={`${id}-hour`}>{text("weekly.hour")}</label>
            <select
              id={`${id}-hour`}
              value={at.hour}
              onChange={(event) => {
                choose({ ...at, hour: Number(event.target.value) });
              }}
            >
              {HOURS.map((hour) => (
                <option key={hour} value={hour}>
                  {hourName.format(Date.UTC(2024, 0, 1, hour))}
                </option>
              ))}
            </select>
          </div>
        </div>
      )}
      <div className="actions at-start">
        <button
          type="button"
          className="quiet"
          disabled={sending || saving}
          onClick={() => void test()}
        >
          {text("weekly.test")}
        </button>
        {sent === "all" && <Done>{text("weekly.sent")}</Done>}
      </div>
      <div role="alert">
        {sent === "some" && <p className="error">{text("weekly.some")}</p>}
        <ErrorText error={error} />
      </div>
      {children}
    </fieldset>
  );
}

/** How the trial went, right at its channel. */
function TestResult({ error }: { error: string | null }) {
  return error === null ? (
    <span role="status" className="ok-line">
      {text("notices.arrived")}
    </span>
  ) : (
    <span role="alert" className="error">
      {text("notices.failed", { reason: error })}
    </span>
  );
}

const GROUPS = ["backups", "server", "access"] as const;
type Group = (typeof GROUPS)[number];

/** Where somebody looks for each of them. */
const GROUP_OF: Record<NoticeEvent, Group> = {
  backup_failed: "backups",
  backup_gaps: "backups",
  backup_overdue: "backups",
  mass_change: "backups",
  store_damaged: "server",
  copy_failed: "server",
  disk_low: "server",
  trial_failed: "backups",
  quota_near: "server",
  folder_empty: "backups",
  nothing_new: "backups",
  server_update: "server",
  drill_due: "server",
  lock_raised: "server",
  lock_lowering: "server",
  clock_jumped: "server",
  rescue_code: "access",
  rescue_used: "access",
  password_known: "access",
  member_added: "access",
  backups_deleted: "backups",
  copy_weakened: "server",
  backups_weakened: "backups",
  member_access: "access",
  device_added: "access",
  trials_off: "server",
  passkey_added: "access",
};

interface EventGroupProps {
  group: Group;
  events: NoticeEvent[];
  change: (some: NoticeEvent[], on: boolean) => void;
  overdue: number;
  setOverdue: (days: number) => void;
}

/** What belongs together, to turn on and off at once or one by one. */
function EventGroup({ group, events, change, overdue, setOverdue }: EventGroupProps) {
  const all = NOTICE_EVENTS.filter((event) => GROUP_OF[event] === group);
  const on = all.filter((event) => events.includes(event)).length;
  return (
    <div className="event-group">
      <Toggle
        label={<strong>{text(`notices.group.${group}`)}</strong>}
        hint={text(`notices.group.${group}.hint`)}
        checked={on === all.length}
        some={on > 0 && on < all.length}
        change={(wanted) => {
          change(all, wanted);
        }}
      />
      <details>
        <summary>{text("notices.each", { on, all: all.length })}</summary>
        <div className="event-list">
          {all.map((event) => (
            <Event
              key={event}
              event={event}
              checked={events.includes(event)}
              change={(wanted) => {
                change([event], wanted);
              }}
              overdue={overdue}
              setOverdue={setOverdue}
            />
          ))}
        </div>
      </details>
    </div>
  );
}

interface EventProps {
  event: NoticeEvent;
  checked: boolean;
  change: (on: boolean) => void;
  overdue: number;
  setOverdue: (days: number) => void;
}

function Event({ event, checked, change, overdue, setOverdue }: EventProps) {
  const id = useId();
  return (
    <>
      <Toggle label={text(`notices.event.${event}`)} checked={checked} change={change} />
      {event === "backup_overdue" && checked && (
        <div className="indented short-field">
          <div className="field">
            <label htmlFor={id}>{text("notices.overdue")}</label>
            <select
              id={id}
              value={overdue}
              onChange={(event) => {
                setOverdue(Number(event.target.value));
              }}
            >
              {[...new Set([...DAYS, overdue])]
                .sort((one, other) => one - other)
                .map((days) => (
                  <option key={days} value={days}>
                    {count(days)}
                  </option>
                ))}
            </select>
          </div>
        </div>
      )}
    </>
  );
}

const NEW_MAIL: MailChannel = {
  type: "mail",
  host: "",
  port: 465,
  security: "tls",
  user: null,
  password: null,
  from: "",
  to: [],
};
const NEW_NTFY: NtfyChannel = { type: "ntfy", url: "https://ntfy.sh", topic: "", token: null };
const NEW_WEBHOOK: WebhookChannel = { type: "webhook", url: "" };

const TYPES = ["mail", "ntfy", "webhook"] as const;

interface ChannelProps {
  start: NoticeChannel | null;
  close: () => void;
  save: (channel: NoticeChannel) => Promise<Answer<unknown> | null>;
}

function Channel({ start, close, save }: ChannelProps) {
  const [type, setType] = useState<NoticeChannel["type"]>(start?.type ?? "mail");
  const [mail, setMail] = useState(start?.type === "mail" ? start : NEW_MAIL);
  const [to, setTo] = useState(mail.to.join(", "));
  const [ntfy, setNtfy] = useState(start?.type === "ntfy" ? start : NEW_NTFY);
  const [webhook, setWebhook] = useState(start?.type === "webhook" ? start : NEW_WEBHOOK);
  // A stored secret is not shown: typing replaces it, an empty field keeps it.
  const [secret, setSecret] = useState("");
  const known = type === "mail" ? mail.password : type === "ntfy" ? ntfy.token : null;
  // The server sends a stored one only to the place it was entered for.
  const samePlace =
    type === "mail"
      ? start?.type === "mail" &&
        start.host === mail.host &&
        start.port === mail.port &&
        start.user === mail.user
      : start?.type === "ntfy" && start.url === ntfy.url;
  // The server takes only its plain address; what stands behind a "?" is mostly a token.
  const [hasQuery, setHasQuery] = useState(false);
  const kept = known !== null && (samePlace || known !== SECRET_KEPT);
  const secretNow = secret === "" ? (kept ? known : null) : secret;
  const { sending, error, send } = useSending();
  const done = async (channel: NoticeChannel) => {
    const answer = await send(() => save(channel));
    if (answer?.ok) close();
  };

  const submit = (event: SubmitEvent) => {
    event.preventDefault();
    if (type === "mail") {
      const user = mail.user?.trim() ?? "";
      void done({
        ...mail,
        user: user === "" ? null : user,
        password: user === "" ? null : secretNow,
        to: to
          .split(/[,;\s]+/)
          .map((address) => address.trim())
          .filter(Boolean),
      });
    } else if (type === "ntfy") {
      if (ntfy.url.includes("?")) {
        setHasQuery(true);
        return;
      }
      void done({ ...ntfy, token: secretNow });
    } else {
      void done(webhook);
    }
  };
  const secretField = (label: string) => (
    <Field
      label={label}
      type="password"
      autoComplete="new-password"
      placeholder={kept ? text("secret.kept") : undefined}
      value={secret}
      change={setSecret}
      required={type === "mail" && known !== null && !kept}
    />
  );
  return (
    <Dialog title={text(start === null ? "notices.add" : `notices.${type}`)} close={close} wide>
      <form onSubmit={submit}>
        {start === null && (
          <Segments
            label={text("kind")}
            options={TYPES.map((one) => [one, text(`notices.${one}`)] as const)}
            value={type}
            choose={(one) => {
              setType(one);
              setSecret("");
            }}
            look="fill"
          />
        )}
        <p className="muted">{text(`notices.${type}.hint`)}</p>
        {type === "mail" && (
          <div className="field-pairs">
            <div className="whole">
              <Field
                label={text("notices.mail.to")}
                hint={text("notices.mail.to.hint")}
                inputMode="email"
                autoComplete="email"
                value={to}
                change={setTo}
                required
              />
            </div>
            <div className="whole">
              <Field
                label={text("notices.mail.from")}
                type="email"
                inputMode="email"
                autoComplete="off"
                value={mail.from}
                change={(from) => {
                  setMail({ ...mail, from });
                }}
                required
              />
            </div>
            <Field
              label={text("notices.mail.host")}
              placeholder="smtp.example.com"
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
              value={mail.host}
              change={(host) => {
                setMail({ ...mail, host });
              }}
              required
            />
            <div className="field">
              <label htmlFor="mail-security">{text("notices.mail.security")}</label>
              <select
                id="mail-security"
                value={mail.security}
                onChange={(event) => {
                  const security = event.target.value === "tls" ? "tls" : "starttls";
                  setMail({ ...mail, security, port: security === "tls" ? 465 : 587 });
                }}
              >
                <option value="tls">TLS (465)</option>
                <option value="starttls">STARTTLS (587)</option>
              </select>
            </div>
            <Field
              label={text("notices.mail.user")}
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
              value={mail.user ?? ""}
              change={(user) => {
                setMail({ ...mail, user });
              }}
            />
            {secretField(text("password.label"))}
          </div>
        )}
        {type === "ntfy" && (
          <div className="field-pairs">
            <Field
              label={text("notices.ntfy.topic")}
              autoComplete="off"
              autoCapitalize="off"
              spellCheck={false}
              value={ntfy.topic}
              change={(topic) => {
                setNtfy({ ...ntfy, topic });
              }}
              required
            />
            <Field
              label={text("notices.ntfy.url")}
              problem={hasQuery ? text("notices.ntfy.query") : undefined}
              type="url"
              inputMode="url"
              autoComplete="off"
              value={ntfy.url}
              change={(url) => {
                setHasQuery(false);
                setNtfy({ ...ntfy, url });
              }}
              required
            />
            <div className="whole">{secretField(text("notices.ntfy.token"))}</div>
          </div>
        )}
        {type === "webhook" && (
          <Field
            label={text("notices.webhook.url")}
            // Shown shortened by the server, so it is no address any more until it is typed anew.
            type="text"
            inputMode="url"
            autoComplete="off"
            autoCapitalize="off"
            spellCheck={false}
            placeholder="https://example.com/hook"
            value={webhook.url}
            change={(url) => {
              setWebhook({ ...webhook, url });
            }}
            required
          />
        )}
        <div role="alert">
          <ErrorText error={error} />
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" disabled={sending}>
            {text("save")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
