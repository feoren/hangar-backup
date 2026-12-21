import { useCallback, useEffect, useState } from "react";

import { fetchSession, logOut, onSignedOut, type SessionInfo } from "./api";
import { DevicePage } from "./DevicePage";
import { forgetDrafts, keepDrafts, releaseDrafts } from "./draft";
import { EditJob, NewJob } from "./JobForm";
import { Icon } from "./Icon";
import { Overview } from "./Overview";
import { RestorePage } from "./RestorePage";
import { Link, parseRoute, useAddress, type Route } from "./router";
import { History, JobPage, RunPage } from "./Runs";
import { Settings } from "./Settings";
import { LoginForm, SetupForm } from "./SignIn";
import { SnapshotPage } from "./SnapshotPage";
import { remember, remembered } from "./stored";
import { text } from "./text";
import { ThemeSwitch } from "./ThemeSwitch";
import { Waiting } from "./ui";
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
      <img src="/logo.svg" alt="" width={72} height={72} />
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

const NAVIGATION: [string, "overview" | "runs" | "settings", Route["page"][]][] = [
  ["/", "overview", ["overview", "device", "new_job", "job", "edit_job"]],
  ["/runs", "runs", ["runs", "run", "snapshot", "restore"]],
  ["/settings", "settings", ["settings"]],
];

interface SignedInProps {
  session: SessionInfo;
  refresh: () => Promise<void>;
}

function SignedIn({ session, refresh }: SignedInProps) {
  const route = parseRoute(useAddress());
  const [folded, setFolded] = useState(() => remembered("menu") === "folded");
  const fold = text(folded ? "menu.unfold" : "menu.fold");
  return (
    <div className="shell" data-folded={folded || undefined}>
      <aside>
        <div className="aside-top">
          <Link to="/" className="brand">
            <img src="/logo.svg" alt="" width={32} height={32} />
            <span className="label">Hangar Backup</span>
          </Link>
          <button
            type="button"
            className="plain fold"
            aria-label={fold}
            title={fold}
            onClick={() => {
              remember("menu", folded ? "open" : "folded");
              setFolded(!folded);
            }}
          >
            <Icon name={folded ? "unfold" : "fold"} />
          </button>
        </div>
        <nav aria-label={text("nav")}>
          {NAVIGATION.map(([to, label, pages]) => (
            <Link
              key={to}
              to={to}
              current={pages.includes(route.page)}
              title={text(`nav.${label}`)}
            >
              <Icon name={label} />
              <span className="label">{text(`nav.${label}`)}</span>
            </Link>
          ))}
        </nav>
        <div className="aside-end">
          <ThemeSwitch />
          {session.serverVersion !== null && <WhatsNewButton version={session.serverVersion} />}
          <button
            type="button"
            className="plain"
            title={text("logout")}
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
    case "settings":
      return <Settings session={session} refresh={refresh} />;
    case "device":
      return <DevicePage key={route.id} id={route.id} />;
    case "new_job":
      return <NewJob key={route.id} deviceId={route.id} />;
    case "job":
      return <JobPage key={route.id} id={route.id} />;
    case "edit_job":
      return <EditJob key={route.id} id={route.id} />;
    case "run":
      return <RunPage key={route.id} id={route.id} />;
    case "restore":
      return <RestorePage key={route.id} id={route.id} />;
    case "snapshot":
      return <SnapshotPage key={route.id} id={route.id} path={route.path} />;
    case "missing":
      return <Waiting error="not_found" />;
  }
}
