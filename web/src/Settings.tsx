import { useEffect, useRef, useState, type ReactNode, type SubmitEvent } from "react";

import { changePassword, fetchRecoveryKey, setRecoveryKeySaved, type SessionInfo } from "./api";
import { FileIcon } from "./FileIcon";
import type { MessageKey } from "./i18n";
import { Icon } from "./Icon";
import { LockPeriod } from "./LockPeriod";
import { Members } from "./Members";
import { NoticeCard } from "./NoticeCard";
import { useRights } from "./rights";
import { Link, navigate, settingsAddress, type SettingsTab } from "./router";
import { SecondCopy } from "./SecondCopy";
import { AgainError, SecondFactorCard, useCode, usePasswordAgain } from "./SecondFactor";
import { SharesCard } from "./Shares";
import { MIN_PASSWORD_CHARS } from "./SignIn";
import { StoreCheck } from "./StoreCheck";
import { TrialPlan } from "./Trials";
import { language, text } from "./text";
import { CopyButton, Done, Field, PageTitle, useSending, Waiting } from "./ui";

interface SettingsProps {
  session: SessionInfo;
  refresh: () => Promise<void>;
  /** `null` for the first one there is. */
  tab: SettingsTab | null;
  /** The card somebody came for. */
  card?: string | null;
}

/** One card, where it is, and what finds it beside its title. */
interface SettingsCard {
  id: string;
  title: MessageKey;
  words: MessageKey[];
  view: ReactNode;
}

interface SettingsPart {
  tab: SettingsTab;
  title: MessageKey;
  hint: string;
  cards: SettingsCard[];
}

/** All settings there are for whoever is signed in. A new card needs one entry here and nothing else. */
function partsOf({ session, refresh }: SettingsProps, manage: boolean): SettingsPart[] {
  const access: SettingsPart = {
    tab: "access",
    title: "settings.access",
    hint:
      session.name === null
        ? text("settings.access.hint")
        : text("settings.access.as", { name: session.name }),
    cards: [
      {
        id: "second-factor",
        title: "factor",
        words: ["factor.text", "factor.codes"],
        view: <SecondFactorCard />,
      },
      {
        id: "password",
        title: "password.label",
        words: ["password.change", "login.submit"],
        view: <Password />,
      },
    ],
  };
  if (!manage) return [access];
  return [
    {
      tab: "told",
      title: "settings.told",
      hint: text("settings.told.hint"),
      cards: [
        {
          id: "notices",
          title: "notices",
          words: ["notices.text", "notices.mail", "notices.ntfy", "notices.webhook", "weekly"],
          view: <NoticeCard />,
        },
      ],
    },
    {
      tab: "safe",
      title: "settings.safe",
      hint: text("settings.safe.hint"),
      cards: [
        {
          id: "key",
          title: "key",
          words: ["key.text", "emergency"],
          view: <RecoveryKey saved={session.recoveryKeySaved} refresh={refresh} />,
        },
        { id: "check", title: "check", words: ["check.text"], view: <StoreCheck /> },
        { id: "trials", title: "trials", words: ["trials.trouble"], view: <TrialPlan /> },
        {
          id: "copy",
          title: "copy2",
          words: ["copy2.text", "copy2.folder", "copy2.folder.hint", "copy2.bucket"],
          view: <SecondCopy />,
        },
        { id: "lock-period", title: "lock", words: ["lock.text"], view: <LockPeriod /> },
      ],
    },
    {
      tab: "people",
      title: "settings.people",
      hint: text("settings.people.hint"),
      cards: [
        {
          id: "members",
          title: "members",
          words: ["members.text", "members.invite", "activity"],
          view: <Members />,
        },
        { id: "shares", title: "shares", words: ["shares.text"], view: <SharesCard /> },
      ],
    },
    access,
  ];
}

export function Settings(props: SettingsProps) {
  const { session, tab, card = null } = props;
  const { manage } = useRights();
  const [query, setQuery] = useState("");
  // Counts the ways to a card, as the same one may be looked for twice.
  const [turn, setTurn] = useState(0);
  const parts = partsOf(props, manage);
  const part = parts.find((one) => one.tab === tab) ?? (tab === null ? parts[0] : undefined);
  // To a member it is as if the other parts were not there.
  if (!part) return <Waiting error="not_found" />;
  return (
    <>
      <PageTitle title={text("nav.settings")} />
      {parts.length > 1 && (
        <div className="settings-bar">
          <nav
            className="tabs"
            aria-label={text("settings.tabs")}
            onClick={() => {
              setQuery("");
            }}
          >
            {parts.map((one) => (
              <Link
                key={one.tab}
                to={settingsAddress(one.tab)}
                current={query.trim() === "" && one === part}
              >
                {text(one.title)}
              </Link>
            ))}
          </nav>
          <SettingsSearch
            parts={parts}
            query={query}
            change={setQuery}
            open={(found) => {
              setQuery("");
              setTurn(turn + 1);
              navigate(settingsAddress(found.tab, found.card.id));
            }}
          />
        </div>
      )}
      {/* What was typed on a card stays there while somebody searches. */}
      <div hidden={query.trim() !== ""}>
        <Group key={part.tab} id={part.tab} title={text(part.title)} hint={part.hint}>
          {part.cards.map((one) => (
            <Place key={one.id} wanted={one.id === card} turn={turn} title={text(one.title)}>
              {one.view}
            </Place>
          ))}
        </Group>
      </div>
      {session.serverVersion !== null && (
        <p className="muted">{text("server.version", { version: session.serverVersion })}</p>
      )}
    </>
  );
}

interface Found {
  tab: SettingsTab;
  part: MessageKey;
  card: SettingsCard;
}

/** Without case and accents, so that "schlussel" finds "Schlüssel". */
const simple = (said: string) =>
  said
    .normalize("NFD")
    .replace(/\p{Mn}/gu, "")
    .toLocaleLowerCase(language);

/** The cards that have every word, those that have them in their title first. */
function findCards(parts: SettingsPart[], query: string): Found[] {
  const words = simple(query)
    .split(/\s+/)
    .filter((word) => word !== "");
  if (words.length === 0) return [];
  const has = (said: string) => words.every((word) => simple(said).includes(word));
  const all = parts.flatMap((part) =>
    part.cards.map((card) => ({ tab: part.tab, part: part.title, card })),
  );
  const named = all.filter(({ card }) => has(text(card.title)));
  const about = all.filter(
    (one) =>
      !named.includes(one) &&
      has([one.card.title, one.part, ...one.card.words].map((key) => text(key)).join(" ")),
  );
  return [...named, ...about];
}

interface SettingsSearchProps {
  parts: SettingsPart[];
  query: string;
  change: (query: string) => void;
  open: (found: Found) => void;
}

/** Finds a card on any of the tabs and goes there. Enter takes the first. */
function SettingsSearch({ parts, query, change, open }: SettingsSearchProps) {
  const found = findCards(parts, query);
  const asked = query.trim() !== "";
  return (
    <>
      <form
        className="search"
        role="search"
        onSubmit={(event) => {
          event.preventDefault();
          if (found[0]) open(found[0]);
        }}
      >
        <FileIcon name="search" size={18} />
        <input
          type="search"
          aria-label={text("settings.search")}
          placeholder={text("settings.search")}
          autoComplete="off"
          enterKeyHint="go"
          value={query}
          onChange={(event) => {
            change(event.target.value);
          }}
          onKeyDown={(event) => {
            if (event.key === "Escape") change("");
          }}
        />
      </form>
      <p role="status" className={asked && found.length === 0 ? "muted" : "unseen"}>
        {asked &&
          (found.length === 0
            ? text("settings.search.none")
            : text("settings.search.found", { count: found.length }))}
      </p>
      {found.length > 0 && (
        <ul className="card settings-found">
          {found.map((one) => (
            <li key={one.card.id}>
              <button
                type="button"
                className="plain"
                onClick={() => {
                  open(one);
                }}
              >
                <strong>{text(one.card.title)}</strong>
                {text(one.part) !== text(one.card.title) && <small>{text(one.part)}</small>}
              </button>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

/** The cards load one by one and push each other down; for as long the one that is looked for stays in sight. */
const SETTLES_MS = 2500;

interface PlaceProps {
  /** Somebody came for this card. */
  wanted: boolean;
  turn: number;
  title: string;
  children: ReactNode;
}

/** A card that can be gone to: it comes into sight, takes the focus and stands out until that
 * goes on. */
function Place({ wanted, turn, title, children }: PlaceProps) {
  const place = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const element = place.current;
    if (!wanted || !element) return;
    const show = () => {
      element.scrollIntoView({ block: "start" });
    };
    element.tabIndex = -1;
    element.focus({ preventScroll: true });
    show();
    const watch = new ResizeObserver(show);
    if (element.parentElement) for (const one of element.parentElement.children) watch.observe(one);
    // Whoever moves on is not pulled back.
    const stop = () => {
      watch.disconnect();
    };
    const timer = setTimeout(stop, SETTLES_MS);
    const moves = ["wheel", "touchstart", "pointerdown", "keydown"] as const;
    for (const move of moves) window.addEventListener(move, stop, { once: true, passive: true });
    const leave = () => {
      element.removeAttribute("tabindex");
    };
    element.addEventListener("focusout", leave, { once: true });
    return () => {
      stop();
      clearTimeout(timer);
      for (const move of moves) window.removeEventListener(move, stop);
      element.removeEventListener("focusout", leave);
    };
  }, [wanted, turn]);
  return (
    <div ref={place} className="settings-place" role="group" aria-label={title}>
      {children}
    </div>
  );
}

interface GroupProps {
  id: string;
  title: string;
  hint: string;
  children: ReactNode;
}

/** Settings that belong together, with what they are about beside them. */
function Group({ id, title, hint, children }: GroupProps) {
  return (
    <section className="settings-group" aria-labelledby={id}>
      <header>
        <h2 id={id}>{title}</h2>
        <p className="muted">{hint}</p>
      </header>
      <div className="settings-list">{children}</div>
    </section>
  );
}

interface RecoveryKeyProps {
  saved: boolean;
  refresh: () => Promise<void>;
}

function RecoveryKey({ saved, refresh }: RecoveryKeyProps) {
  const again = usePasswordAgain();
  const [key, setKey] = useState<string | null>(null);
  // Once it is saved it is rarely needed: the question for the password waits behind a button.
  const [asked, setAsked] = useState(!saved);
  const { sending, error, retryAfter, send } = useSending();
  const factor = useCode(error);
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const answer = await send(() => fetchRecoveryKey(again.password, factor.code));
    // Asked for the code, or mistyped it: the password was right and stays.
    if (
      !answer ||
      factor.asks(answer) ||
      again.refused(answer) ||
      (!answer.ok && (answer.error === "code" || answer.error === "code_paused"))
    )
      return;
    again.clear();
    if (!answer.ok) return;
    factor.forget();
    setKey(answer.value);
  };
  const confirm = async () => {
    const answer = await send(setRecoveryKeySaved);
    if (!answer?.ok) return;
    setKey(null);
    setAsked(false);
    await refresh();
  };
  return (
    <section className="settings card">
      <h3>
        <Icon name="key" />
        {text("key")}
      </h3>
      <p>{text("key.text")}</p>
      {saved ? (
        <p className="ok-line">{text("key.done")}</p>
      ) : (
        <p className="notice">{text("key.unsaved")}</p>
      )}
      {!asked ? (
        <div className="actions at-start">
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setAsked(true);
            }}
          >
            {text("key.show")}
          </button>
        </div>
      ) : key === null ? (
        <form onSubmit={(event) => void submit(event)}>
          <Field label={text("password.label")} {...again.input} />
          {factor.field}
          <div className="actions">
            <button type="submit" className={saved ? "quiet" : undefined} disabled={sending}>
              {text("key.show")}
            </button>
          </div>
        </form>
      ) : (
        <>
          <pre className="command key-value">{key}</pre>
          <div className="actions">
            <CopyButton value={key} />
            <button type="button" disabled={sending} onClick={() => void confirm()}>
              {text("key.saved")}
            </button>
          </div>
        </>
      )}
      <div role="alert">
        <AgainError error={factor.error} retryAfter={retryAfter} />
      </div>
      <p>
        {text("emergency.text")} <Link to="/emergency">{text("emergency.open")}</Link>
      </p>
    </section>
  );
}

function Password() {
  const { manage } = useRights();
  const old = usePasswordAgain();
  const [password, setPassword] = useState("");
  const [repeated, setRepeated] = useState("");
  const [problem, setProblem] = useState<"password.short" | "password.differs" | null>(null);
  const [changed, setChanged] = useState(false);
  const [open, setOpen] = useState(false);
  const { sending, error, retryAfter, send } = useSending();
  const factor = useCode(error);

  const check = () => {
    if (Array.from(password).length < MIN_PASSWORD_CHARS) return "password.short";
    return password === repeated ? null : "password.differs";
  };
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    setChanged(false);
    const found = check();
    setProblem(found);
    if (found) return;
    const answer = await send(() => changePassword(old.password, password, factor.code));
    if (factor.asks(answer) || old.refused(answer) || !answer?.ok) return;
    factor.forget();
    old.clear();
    setPassword("");
    setRepeated("");
    setChanged(true);
    setOpen(false);
  };
  return (
    <section className="settings card">
      <h3>
        <Icon name="lock" />
        {text("password.label")}
      </h3>
      {!open && (
        <div className="actions at-start">
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setChanged(false);
              setOpen(true);
            }}
          >
            {text("password.change")}
          </button>
          {changed && <Done>{text("password.changed")}</Done>}
        </div>
      )}
      {open && (
        <>
          <p>{text(manage ? "password.change.text" : "password.change.own")}</p>
          <form onSubmit={(event) => void submit(event)}>
            <Field label={text("password.old")} {...old.input} autoFocus />
            <Field
              label={text("password.new")}
              hint={text("password.rule")}
              type="password"
              autoComplete="new-password"
              value={password}
              change={setPassword}
              required
            />
            <Field
              label={text("password.repeat")}
              type="password"
              autoComplete="new-password"
              value={repeated}
              change={setRepeated}
              required
            />
            {factor.field}
            <div role="alert">
              {problem && <p className="error">{text(problem)}</p>}
              <AgainError error={factor.error} retryAfter={retryAfter} />
            </div>
            <div className="actions">
              <button
                type="button"
                className="quiet"
                onClick={() => {
                  setOpen(false);
                  setProblem(null);
                  factor.forget();
                }}
              >
                {text("cancel")}
              </button>
              <button type="submit" disabled={sending}>
                {text("password.change")}
              </button>
            </div>
          </form>
        </>
      )}
    </section>
  );
}
