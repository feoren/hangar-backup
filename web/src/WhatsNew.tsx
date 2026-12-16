import { useEffect, useState } from "react";

import { CHANGELOG, release } from "./changelog";
import { date } from "./format";
import { Icon } from "./Icon";
import { remember, remembered } from "./stored";
import { language, text } from "./text";
import { Dialog } from "./ui";

/** The version in the menu. It opens what is new, and does so by itself once after an update. */
export function WhatsNewButton({ version }: { version: string }) {
  const [open, setOpen] = useState(() => {
    const seen = remembered("seen-version");
    return seen !== null && seen !== release(version);
  });
  useEffect(() => {
    remember("seen-version", release(version));
  }, [version]);
  return (
    <>
      <button
        type="button"
        className="plain"
        title={text("whatsnew")}
        onClick={() => {
          setOpen(true);
        }}
      >
        <Icon name="news" />
        <span className="label">
          {text("whatsnew")}
          <small>{version}</small>
        </span>
      </button>
      {open && (
        <WhatsNew
          version={version}
          close={() => {
            setOpen(false);
          }}
        />
      )}
    </>
  );
}

function WhatsNew({ version, close }: { version: string; close: () => void }) {
  return (
    <Dialog title={text("whatsnew")} close={close} wide>
      <div className="news">
        {CHANGELOG.map((entry, index) => {
          const current = entry.version === release(version);
          return (
            <details key={entry.version} open={index === 0}>
              <summary>
                <strong>{current ? version : entry.version}</strong>
                {current && <span className="badge">{text("whatsnew.current")}</span>}
                <small>
                  {entry.date === null ? text("whatsnew.upcoming") : date(Date.parse(entry.date))}
                </small>
              </summary>
              <ul>
                {entry.items.map((item, line) => (
                  <li key={line}>{item[language]}</li>
                ))}
              </ul>
            </details>
          );
        })}
      </div>
      <div className="actions">
        <button type="button" className="quiet" onClick={close}>
          {text("close")}
        </button>
      </div>
    </Dialog>
  );
}
