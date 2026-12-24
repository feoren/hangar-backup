import { useCallback, useEffect, useState } from "react";

import { fetchSession, logOut, onSignedOut, type SessionInfo } from "./api";
import { ChangesPage } from "./ChangesPage";
import { DevicePage } from "./DevicePage";
import { DeviceSearchPage } from "./DeviceSearchPage";
import { forgetDrafts, keepDrafts, releaseDrafts } from "./draft";
import { EditJob, NewJob } from "./JobForm";
import type { MessageKey } from "./i18n";
import { Icon, type IconName } from "./Icon";
import { LargePage } from "./LargePage";
import { MovedPage, MovePage } from "./MovePage";
import { Overview } from "./Overview";
import { RestorePage } from "./RestorePage";
import { Link, parseRoute, useAddress, type Route } from "./router";
import { History, JobPage, RunPage } from "./Runs";
import { Settings } from "./Settings";
import { LoginForm, SetupForm } from "./SignIn";
import { SnapshotPage } from "./SnapshotPage";
import { StatisticsPage } from "./StatisticsPage";
import { remember, remembered } from "./stored";
import { text } from "./text";
import { ThemeSwitch } from "./ThemeSwitch";
import { Waiting } from "./ui";
import { VersionsPage } from "./VersionsPage";
import { WhatsNewButton } from "./WhatsNew";

export function App() {
  // `undefined` while the answer is on its way, `null` when there is none.
  const [session, setSession] = useState<SessionInfo | null>();
  const refresh = useCallback(async () => {
    const answer = await fetchSession();
    take(answer);
    setSession(answer.ok ? answer.value : null);
  }, []);

  useEffect(() => {
    let current = true;
    const look = () => {
      void fetchSession().then((answer) => {
        if (!current) return;
        take(answer);
        setSession(answer.ok ? answer.value : null);
      });
    };
    onSignedOut(() => {
      // A job form that closes now keeps what was typed, for after signing in again.
      keepDrafts();
      look();
    });
    look();
    return () => {
      current = false;
    };
  }, []);

  if (session?.state === "signed_in") return <SignedIn session={session} refresh={refresh} />;
  return (
    <main className="start">
      <img src={`${import.meta.env.BASE_URL}logo.svg`} alt="" width={72} height={72} />
      <h1>Hangar Backup</h1>
      <Entrance session={session} refresh={refresh} />
      <ThemeSwitch />
    </main>
  );
}

/** Once signed in again, a form that closes takes its draft along as before. */
function take(answer: Awaited<ReturnType<typeof fetchSession>>) {
  if (answer.ok && answer.value.state === "signed_in") releaseDrafts();
}

interface EntranceProps {
  session: SessionInfo | null | undefined;
  refresh: () => Promise<void>;
}

function Entrance({ session, refresh }: EntranceProps) {
  if (session === undefined) return <p role="status">{text("server.checking")}</p>;
  if (session === null) {
    return (
      <>
        <p role="status" data-state="down">
          {text("error.unreachable")}
        </p>
        <button type="button" onClick={() => void refresh()}>
          {text("retry")}
        </button>
      </>
    );
  }
  return session.state === "setup" ? <SetupForm done={refresh} /> : <LoginForm done={refresh} />;
}

const NAVIGATION: { to: string; icon: IconName; name: MessageKey; pages: Route["page"][] }[] = [
  {
    to: "/",
    icon: "overview",
    name: "nav.overview",
    pages: ["overview", "device", "new_job", "job", "edit_job", "large", "search", "move", "moved"],
  },
  {
    to: "/runs",
    icon: "runs",
    name: "nav.runs",
    pages: ["runs", "run", "snapshot", "restore", "versions", "changes"],
  },
  { to: "/statistics", icon: "statistics", name: "statistics", pages: ["statistics"] },
  { to: "/settings", icon: "settings", name: "nav.settings", pages: ["settings"] },
];

interface SignedInProps {
  session: SessionInfo;
  refresh: () => Promise<void>;
}

function SignedIn({ session, refresh }: SignedInProps) {
  const route = parseRoute(useAddress());
  const [folded, setFolded] = useState(() => remembered("menu") === "folded");
  const fold = text(folded ? "menu.unfold" : "menu.fold");
  // The names say it themselves while they are there.
  const hint = (name: string) => (folded ? name : undefined);
  return (
    <div className="shell" data-folded={folded || undefined}>
      <div className="side">
        <aside id="menu">
          <Link to="/" className="brand" title={hint("Hangar Backup")}>
            <img src={`${import.meta.env.BASE_URL}logo.svg`} alt="" width={26} height={26} />
            <span className="label">Hangar Backup</span>
          </Link>
          <nav aria-label={text("nav")}>
            {NAVIGATION.map(({ to, icon, name, pages }) => (
              <Link key={to} to={to} current={pages.includes(route.page)} title={hint(text(name))}>
                <Icon name={icon} />
                <span className="label">{text(name)}</span>
              </Link>
            ))}
          </nav>
          <div className="aside-end">
            <ThemeSwitch />
            {session.serverVersion !== null && <WhatsNewButton version={session.serverVersion} />}
            <button
              type="button"
              className="plain"
              title={hint(text("logout"))}
              onClick={() => {
                forgetDrafts();
                void logOut().then(refresh);
              }}
            >
              <Icon name="logout" />
              <span className="label">{text("logout")}</span>
            </button>
          </div>
        </aside>
        {/* On the edge of the menu, outside of what scrolls and is cut off there. */}
        <button
          type="button"
          className="fold"
          aria-label={fold}
          aria-expanded={!folded}
          aria-controls="menu"
          title={fold}
          onClick={() => {
            remember("menu", folded ? "open" : "folded");
            setFolded(!folded);
          }}
        >
          <svg viewBox="0 0 12 12" width="12" height="12" aria-hidden="true">
            <path d="M7.5 2.5 4 6l3.5 3.5" />
          </svg>
        </button>
      </div>
      <main>
        {!session.recoveryKeySaved && route.page !== "settings" && (
          <div className="notice banner">
            <Icon name="key" />
            <p>{text("key.unsaved")}</p>
            <Link to="/settings" className="button quiet">
              {text("key.show")}
            </Link>
          </div>
        )}
        <Page route={route} session={session} refresh={refresh} />
      </main>
    </div>
  );
}

function Page({ route, session, refresh }: SignedInProps & { route: Route }) {
  // The keys make every device, job and run start with an empty page instead of another one's.
  switch (route.page) {
    case "overview":
      return <Overview />;
    case "runs":
      return <History />;
    case "statistics":
      return <StatisticsPage />;
    case "settings":
      return <Settings session={session} refresh={refresh} />;
    case "device":
      return <DevicePage key={route.id} id={route.id} />;
    case "new_job":
      return (
        <NewJob
          key={`${String(route.id)} ${route.paths.join("\n")}`}
          deviceId={route.id}
          paths={route.paths}
        />
      );
    case "job":
      return <JobPage key={route.id} id={route.id} />;
    case "edit_job":
      return <EditJob key={route.id} id={route.id} />;
    case "large":
      return <LargePage key={route.id} id={route.id} path={route.path} />;
    case "run":
      return <RunPage key={route.id} id={route.id} />;
    case "restore":
      return <RestorePage key={route.id} id={route.id} />;
    case "snapshot":
      return <SnapshotPage key={route.id} id={route.id} path={route.path} />;
    case "versions":
      return (
        <VersionsPage key={`${String(route.id)} ${route.path}`} id={route.id} path={route.path} />
      );
    case "changes":
      return (
        <ChangesPage
          key={`${String(route.id)} ${String(route.since)}`}
          id={route.id}
          since={route.since}
        />
      );
    case "search":
      return <DeviceSearchPage key={route.id} id={route.id} query={route.query} />;
    case "move":
      return <MovePage key={route.id} id={route.id} />;
    case "moved":
      return (
        <MovedPage
          key={`${route.jobs.join()} ${route.restores.join()}`}
          id={route.id}
          jobs={route.jobs}
          restores={route.restores}
        />
      );
    case "missing":
      return <Waiting error="not_found" />;
  }
}
