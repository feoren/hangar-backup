// The sheet for the drawer: everything somebody needs when this page cannot be reached any more.
// It is made to be printed, black on white on one or two pages.

import { useId, useState } from "react";

import { isLocalHost } from "./address";
import {
  fetchDevices,
  fetchDownloads,
  fetchJobs,
  fetchRecoveryKey,
  type Answer,
  type Device,
  type Identity,
  type Job,
} from "./api";
import { serverNow } from "./calendar";
import { knowsDisks, serverGuide } from "./disks";
import { date, release } from "./format";
import { Icon } from "./Icon";
import { PasswordDialog } from "./Identify";
import { Link, settingsAddress } from "./router";
import { several } from "./Schedule";
import { text } from "./text";
import { belowSettings } from "./trail";
import { PageTitle, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";
import { fetchCopy, type CopyTarget } from "./watch";

interface Sheet {
  devices: Device[];
  jobs: Job[];
  /** Where the second copy lies; `undefined` when nobody could say. */
  copy: CopyTarget | null | undefined;
  /** Of the certificate of the server; `null` without one of its own or when nobody could say. */
  fingerprint: string | null;
  nowMs: number;
}

async function fetchSheet(): Promise<Answer<Sheet>> {
  const [devices, jobs, copy, downloads] = await Promise.all([
    fetchDevices(),
    fetchJobs(),
    fetchCopy(),
    fetchDownloads(),
  ]);
  if (!devices.ok) return devices;
  if (!jobs.ok) return jobs;
  return {
    ok: true,
    value: {
      devices: devices.value.filter((device) => !device.detached),
      jobs: jobs.value,
      copy: copy.ok ? copy.value.settings.target : undefined,
      fingerprint: downloads.ok ? downloads.value.fingerprint : null,
      nowMs: serverNow(),
    },
  };
}

export function EmergencyPage({ version }: { version: string | null }) {
  const { value, error, reload } = useLoaded(fetchSheet, null);
  if (!value) return <Waiting error={error} retry={reload} />;
  const { nowMs } = value;
  return (
    <>
      <PageTitle title={text("emergency")} trail={belowSettings("safe")}>
        <button
          type="button"
          onClick={() => {
            window.print();
          }}
        >
          {text("emergency.print")}
        </button>
      </PageTitle>
      <p className="muted off-paper">{text("emergency.intro")}</p>
      {isLocalHost(location.hostname) && <p className="notice off-paper">{text("rescue.local")}</p>}
      <article className="sheet">
        <p className="muted">{text("emergency.as_of", { when: date(nowMs) })}</p>
        <Server version={version} copy={value.copy} fingerprint={value.fingerprint} />
        <Computers {...value} />
        <Cases {...value} version={version} />
        <Notes />
      </article>
    </>
  );
}

const copyText = (copy: CopyTarget | null) => {
  if (copy === null) return text("emergency.copy.none");
  if (copy.type === "folder") return text("copy2.folder");
  return [copy.endpoint, copy.bucket, copy.prefix].filter((part) => part !== "").join(", ");
};

function Server({
  version,
  copy,
  fingerprint,
}: Pick<Sheet, "copy" | "fingerprint"> & { version: string | null }) {
  // Only here, for as long as the page is open: it is never kept anywhere.
  const [key, setKey] = useState<string | null>(null);
  const [asking, setAsking] = useState(false);
  const request = async ({ password, code }: Identity) => {
    const answer = await fetchRecoveryKey(password, code);
    if (answer.ok) setKey(answer.value);
    return answer;
  };
  return (
    <section className="card" aria-labelledby="sheet-server">
      <h2 id="sheet-server">{text("emergency.server")}</h2>
      <dl>
        <div>
          <dt>{text("rescue.address")}</dt>
          <dd>
            <code>{location.origin}</code>
          </dd>
        </div>
        {version !== null && (
          <div>
            <dt>{text("emergency.version")}</dt>
            <dd>{version}</dd>
          </div>
        )}
        {copy !== undefined && (
          <div>
            <dt>{text("copy2")}</dt>
            <dd>
              {copyText(copy)}{" "}
              {copy === null && (
                <Link to={settingsAddress("safe", "copy")} className="off-paper">
                  {text("emergency.copy.set_up")}
                </Link>
              )}
            </dd>
          </div>
        )}
        {fingerprint !== null && (
          <div className="whole">
            <dt>{text("emergency.fingerprint")}</dt>
            <dd>
              <code>{fingerprint}</code>
            </dd>
          </div>
        )}
        <div className="whole">
          <dt>{text("key")}</dt>
          <dd>
            {key === null ? (
              <span className="to-fill">{text("emergency.key.where")}</span>
            ) : (
              <code className="sheet-key">{key}</code>
            )}
          </dd>
        </div>
      </dl>
      {key !== null && <p className="notice">{text("emergency.key.on")}</p>}
      <div className="actions at-start off-paper">
        {key === null ? (
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setAsking(true);
            }}
          >
            <Icon name="key" />
            {text("emergency.key.add")}
          </button>
        ) : (
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setKey(null);
            }}
          >
            {text("emergency.key.remove")}
          </button>
        )}
      </div>
      {asking && (
        <PasswordDialog
          title={text("emergency.key.add")}
          action={text("emergency.key.add")}
          request={request}
          done={() => {
            setAsking(false);
          }}
          close={() => {
            setAsking(false);
          }}
        >
          {text("emergency.key.warning")}
        </PasswordDialog>
      )}
    </section>
  );
}

const jobsOf = (device: Device, jobs: Job[]) => jobs.filter((job) => job.deviceId === device.id);

function Computers({ devices, jobs }: Pick<Sheet, "devices" | "jobs">) {
  return (
    <section className="card" aria-labelledby="sheet-computers">
      <h2 id="sheet-computers">{text("devices")}</h2>
      {devices.length === 0 ? (
        <p>{text("emergency.no_computer")}</p>
      ) : (
        <ul className="sheet-computers">
          {devices.map((device) => {
            const own = jobsOf(device, jobs);
            return (
              <li key={device.id}>
                <strong>{device.name}</strong>
                <span>{device.osVersion}</span>
                <span>
                  {own.length === 0
                    ? text("emergency.no_job")
                    : several.format(own.map(({ name }) => name))}
                </span>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

function Cases({
  devices,
  jobs,
  version,
}: Pick<Sheet, "devices" | "jobs"> & { version: string | null }) {
  const address = location.origin;
  // Only of these a whole disk comes back with the boot stick.
  const whole = devices.filter(
    (device) => knowsDisks(device) && jobsOf(device, jobs).some((job) => job.image?.disk),
  );
  const guide = serverGuide(release(version ?? ""));
  return (
    <section className="card sheet-cases" aria-labelledby="sheet-cases">
      <h2 id="sheet-cases">{text("emergency.cases")}</h2>
      <h3>{text("emergency.file")}</h3>
      <ol>
        <li>{text("emergency.file.open", { address })}</li>
        <li>{text("emergency.file.search", { button: text("nav.files") })}</li>
        <li>{text("emergency.file.back")}</li>
      </ol>
      <h3>{text("emergency.computer")}</h3>
      <ol>
        <li>{text("emergency.computer.open", { address })}</li>
        {whole.length > 0 && (
          <li>
            {text("emergency.computer.stick", {
              computers: several.format(whole.map(({ name }) => name)),
              // The part of the computer's page first, then what to press there.
              button: `${text("nav.files")} > ${text("rescue.open")}`,
            })}
          </li>
        )}
        <li>
          {text(whole.length > 0 ? "emergency.computer.others" : "emergency.computer.new", {
            button: `${text("nav.settings")} > ${text("move")}`,
          })}
        </li>
      </ol>
      <h3>{text("emergency.lost")}</h3>
      <ol>
        <li>{text("emergency.lost.keep")}</li>
        <li>{text("emergency.lost.need")}</li>
        <li>
          {text("emergency.lost.guide")}{" "}
          {version !== null && (
            <a href={guide} target="_blank" rel="noopener noreferrer">
              {guide.replace("https://", "")}
            </a>
          )}
        </li>
      </ol>
    </section>
  );
}

/** On paper what was typed, or empty lines for a pen. */
function Notes() {
  const id = useId();
  const [notes, setNotes] = useState("");
  return (
    <section className="card" aria-labelledby={`${id}-title`}>
      <h2 id={`${id}-title`}>
        <label htmlFor={id}>{text("emergency.notes")}</label>
      </h2>
      <p id={`${id}-hint`} className="muted off-paper">
        {text("emergency.notes.hint")}
      </p>
      <textarea
        id={id}
        className="off-paper"
        rows={4}
        aria-describedby={`${id}-hint`}
        value={notes}
        onChange={(event) => {
          setNotes(event.target.value);
        }}
      />
      {/* A field prints only what is in sight of it. */}
      <div className="sheet-notes" aria-hidden="true">
        {notes}
      </div>
    </section>
  );
}
