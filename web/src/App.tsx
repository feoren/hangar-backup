import { useCallback, useEffect, useState } from "react";

import { fetchSession, logOut, type SessionInfo } from "./api";
import { LoginForm, SetupForm } from "./SignIn";
import { text } from "./text";

export function App() {
  // `undefined` while the answer is on its way, `null` when there is none.
  const [session, setSession] = useState<SessionInfo | null>();
  const refresh = useCallback(async () => {
    setSession(await fetchSession());
  }, []);

  useEffect(() => {
    let current = true;
    void fetchSession().then((answer) => {
      if (current) setSession(answer);
    });
    return () => {
      current = false;
    };
  }, []);

  return (
    <main className="start">
      <img src="/logo.svg" alt="" width={72} height={72} />
      <h1>Hangar Backup</h1>
      <Content session={session} refresh={refresh} />
    </main>
  );
}

interface ContentProps {
  session: SessionInfo | null | undefined;
  refresh: () => Promise<void>;
}

function Content({ session, refresh }: ContentProps) {
  if (session === undefined) return <p role="status">{text("server.checking")}</p>;
  if (session === null) {
    return (
      <p role="status" data-state="down">
        {text("server.down")}
      </p>
    );
  }
  switch (session.state) {
    case "setup":
      return <SetupForm done={refresh} />;
    case "signed_out":
      return <LoginForm done={refresh} />;
    case "signed_in":
      return (
        <>
          <p role="status">{text("server.up", { version: session.serverVersion })}</p>
          <p>{text("home.text")}</p>
          <button type="button" onClick={() => void logOut().then(refresh)}>
            {text("logout")}
          </button>
        </>
      );
  }
}
