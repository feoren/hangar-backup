import { useCallback, useEffect, useState } from "react";

import { fetchSession, logOut, onSignedOut, type SessionInfo } from "./api";
import { DevicePage } from "./DevicePage";
import { EditJob, NewJob } from "./JobForm";
import type { MessageKey } from "./i18n";
import { Overview } from "./Overview";
import { RestorePage } from "./RestorePage";
import { Link, parseRoute, useAddress, type Route } from "./router";
import { History, JobPage, RunPage } from "./Runs";
import { Settings } from "./Settings";
import { LoginForm, SetupForm } from "./SignIn";
import { SnapshotPage } from "./SnapshotPage";
import { text } from "./text";
import { Waiting } from "./ui";

export function App() {
  // `undefined` while the answer is on its way, `null` when there is none.
  const [session, setSession] = useState<SessionInfo | null>();
  const refresh = useCallback(async () => {
    const answer = await fetchSession();
    setSession(answer.ok ? answer.value : null);
  }, []);

  useEffect(() => {
    let current = true;
    const look = () => {
      void fetchSession().then((answer) => {
        if (current) setSession(answer.ok ? answer.value : null);
      });
    };
    onSignedOut(look);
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
    </main>
  );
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

const NAVIGATION: [string, MessageKey, Route["page"][]][] = [
  ["/", "nav.overview", ["overview", "device", "new_job", "job", "edit_job"]],
  ["/runs", "nav.runs", ["runs", "run", "snapshot", "restore"]],
  ["/settings", "nav.settings", ["settings"]],
];

interface SignedInProps {
  session: SessionInfo;
  refresh: () => Promise<void>;
}

function SignedIn({ session, refresh }: SignedInProps) {
  const route = parseRoute(useAddress());
  return (
    <div className="shell">
      <aside>
        <Link to="/" className="brand">
          <img src="/logo.svg" alt="" width={28} height={28} />
          Hangar Backup
        </Link>
        <nav aria-label={text("nav")}>
          {NAVIGATION.map(([to, label, pages]) => (
            <Link key={to} to={to} current={pages.includes(route.page)}>
              {text(label)}
            </Link>
          ))}
        </nav>
        <button type="button" className="quiet" onClick={() => void logOut().then(refresh)}>
          {text("logout")}
        </button>
      </aside>
      <main>
        {!session.recoveryKeySaved && route.page !== "settings" && (
          <p className="notice">
            {text("key.unsaved")} <Link to="/settings">{text("key.show")}</Link>
          </p>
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
