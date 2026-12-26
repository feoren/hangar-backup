import { useCallback, useEffect, useState } from "react";

import { fetchSession, logOut, onSignedOut, type SessionInfo } from "./api";
import { ActivityPage } from "./ActivityPage";
import { AtPage } from "./AtPage";
import { ChangesPage } from "./ChangesPage";
import { CoverPage } from "./CoverPage";
import { DevicePage, DeviceSettingsPage } from "./DevicePage";
import { DeviceSearchPage } from "./DeviceSearchPage";
import { draftsBelongTo, forgetDrafts, keepDrafts, releaseDrafts } from "./draft";
import { DrillPage } from "./DrillPage";
import { EmergencyPage } from "./EmergencyPage";
import { FindPage } from "./FindPage";
import { EditJob, NewJob } from "./JobForm";
import type { MessageKey } from "./i18n";
import { Icon, type IconName } from "./Icon";
import { forgetJoinCode, useJoinCode } from "./join";
import { LargePage } from "./LargePage";
import { MovedPage, MovePage } from "./MovePage";
import { Overview } from "./Overview";
import { QuickButton, QuickSearch, useQuickKey } from "./QuickSearch";
import { RescuePage } from "./RescuePage";
import { RestorePage } from "./RestorePage";
import { rightsOf, RightsContext, useRights } from "./rights";
import { Link, navigate, parseRoute, settingsAddress, useAddress, type Route } from "./router";
import { History, JobPage, RunPage } from "./Runs";
import { ServerUpdateHint } from "./ServerUpdateCard";
import { Settings } from "./Settings";
import { SharedPage } from "./SharedPage";
import { JoinForm, LoginForm, SetupForm } from "./SignIn";
import { SnapshotPage } from "./SnapshotPage";
import { StartPage } from "./StartPage";
import { StatisticsPage } from "./StatisticsPage";
import { remember, remembered } from "./stored";
import { text } from "./text";
import { ThemeSwitch } from "./ThemeSwitch";
import { TransferPage } from "./TransferPage";
import { Waiting } from "./ui";
import { VersionsPage } from "./VersionsPage";
import { WhatsNewButton } from "./WhatsNew";

export function App() {
  // Whoever opens the link of a shared file is asked for nothing.
  return parseRoute(useAddress()).page === "share" ? <SharedPage /> : <Main />;
}

function Main() {
  const joinCode = useJoinCode();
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

  const signedIn = session?.state === "signed_in";
  // An invite comes first, also where somebody is signed in: the link was opened just now.
  const joining = joinCode !== null && session && session.state !== "setup";
  if (signedIn && !joining) {
    return (
      <RightsContext value={rightsOf(session.role)}>
        {/* Nothing one of them has seen or typed is left for the next. */}
        <SignedIn key={session.name ?? ""} session={session} refresh={refresh} />
      </RightsContext>
    );
  }
  return (
    <main className="start">
      <img src={`${import.meta.env.BASE_URL}logo.svg`} alt="" width={72} height={72} />
      <h1>Hangar Backup</h1>
      {joining ? (
        <JoinForm
          key={joinCode}
          code={joinCode}
          signedIn={signedIn}
          leave={forgetJoinCode}
          done={async () => {
            // Whatever address the browser was at belonged to whoever was here before.
            navigate("/", "replace");
            await refresh();
            forgetJoinCode();
          }}
        />
      ) : (
        <Entrance session={session} refresh={refresh} />
      )}
      <ThemeSwitch />
    </main>
  );
}

/** Once signed in again, a form that closes takes its draft along as before. What somebody else
 * typed before in this tab is thrown away. */
function take(answer: Awaited<ReturnType<typeof fetchSession>>) {
  if (!answer.ok || answer.value.state !== "signed_in") return;
  releaseDrafts();
  draftsBelongTo(`${answer.value.role} ${answer.value.name ?? ""}`);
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
  return session.state === "setup" ? (
    <SetupForm
      done={async () => {
        // The first steps, from the recovery key to the first backup.
        navigate("/start", "replace");
        await refresh();
      }}
    />
  ) : (
    <LoginForm done={refresh} hasMembers={session.hasMembers} />
  );
}

const NAVIGATION: { to: string; icon: IconName; name: MessageKey; pages: Route["page"][] }[] = [
  {
    to: "/",
    icon: "overview",
    name: "nav.overview",
    pages: [
      "overview",
      "device",
      "new_job",
      "job",
      "edit_job",
      "transfer",
      "large",
      "search",
      "move",
      "moved",
      "rescue",
      "cover",
      "start",
      "device_settings",
      "run",
      "snapshot",
      "versions",
      "changes",
      "at",
    ],
  },
  { to: "/search", icon: "file", name: "nav.files", pages: ["find"] },
  {
    to: "/runs",
    icon: "runs",
    name: "nav.runs",
    pages: ["runs", "restore"],
  },
  { to: "/statistics", icon: "statistics", name: "statistics", pages: ["statistics"] },
  {
    to: "/settings",
    icon: "settings",
    name: "nav.settings",
    pages: ["settings", "activity", "emergency", "drill"],
  },
];

interface SignedInProps {
  session: SessionInfo;
  refresh: () => Promise<void>;
}

function SignedIn({ session, refresh }: SignedInProps) {
  const route = parseRoute(useAddress());
  const rights = useRights();
  const [folded, setFolded] = useState(() => remembered("menu") === "folded");
  const [searching, setSearching] = useState(false);
  const search = useCallback(() => {
    setSearching(true);
  }, []);
  useQuickKey(search);
  // There the card of the key says it itself.
  const besideKey = route.page === "start" || (route.page === "settings" && route.tab === "safe");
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
          <QuickButton open={search} folded={folded} />
          <nav aria-label={text("nav")}>
            {NAVIGATION.filter(({ to }) => rights.opens(parseRoute(to).page)).map(
              ({ to, icon, name, pages }) => (
                <Link
                  key={to}
                  to={to}
                  current={pages.includes(route.page)}
                  title={hint(text(name))}
                >
                  <Icon name={icon} />
                  <span className="label">{text(name)}</span>
                </Link>
              ),
            )}
          </nav>
          <div className="aside-end">
            <ServerUpdateHint folded={folded} />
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
      {searching && (
        <QuickSearch
          close={() => {
            setSearching(false);
          }}
        />
      )}
      <main>
        {rights.manage && !session.recoveryKeySaved && !besideKey && (
          <div className="notice banner">
            <Icon name="key" />
            <p>{text("key.unsaved")}</p>
            <Link to={settingsAddress("safe", "key")} className="button quiet">
              {text("key.show")}
            </Link>
          </div>
        )}
        {rights.opens(route.page) ? (
          <Page route={route} session={session} refresh={refresh} />
        ) : (
          // To a member it is as if it were not there; the server says the same.
          <Waiting error="not_found" />
        )}
      </main>
    </div>
  );
}

function Page({ route, session, refresh }: SignedInProps & { route: Route }) {
  // The keys make every device, job and run start with an empty page instead of another one's.
  switch (route.page) {
    case "overview":
      return <Overview keySaved={session.recoveryKeySaved} />;
    case "start":
      return <StartPage keySaved={session.recoveryKeySaved} refresh={refresh} />;
    case "runs":
      return <History filter={route} />;
    case "find":
      return <FindPage query={route.query} />;
    case "statistics":
      return <StatisticsPage />;
    case "settings":
      return <Settings session={session} refresh={refresh} tab={route.tab} card={route.card} />;
    case "emergency":
      return <EmergencyPage version={session.serverVersion} />;
    case "drill":
      return <DrillPage />;
    case "transfer":
      return <TransferPage key={route.id} id={route.id} />;
    case "activity":
      return <ActivityPage />;
    case "device":
      return <DevicePage key={route.id} id={route.id} />;
    case "device_settings":
      return <DeviceSettingsPage key={route.id} id={route.id} />;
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
      // Without a key: from one backup of a job to the next the page stays.
      return <SnapshotPage id={route.id} path={route.path} partition={route.partition} />;
    case "cover":
      return <CoverPage key={route.id} id={route.id} path={route.path} />;
    case "at":
      return <AtPage key={`${String(route.id)} ${route.path}`} id={route.id} path={route.path} />;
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
    case "rescue":
      return <RescuePage key={route.id} id={route.id} />;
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
    case "share":
    case "missing":
      return <Waiting error="not_found" />;
  }
}
