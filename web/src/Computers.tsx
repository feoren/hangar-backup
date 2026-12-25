// The computers of the overview: large or compact, and by their groups where there are some.

import { useState } from "react";

import type { Device } from "./api";
import { ago } from "./format";
import { Icon } from "./Icon";
import { groupsOf, isGrouped, type Group } from "./look";
import { LookIcon } from "./LookDialog";
import { JobList, Presence, type Everything } from "./Overview";
import { Paused, PauseMenu } from "./Pause";
import { QuotaLine } from "./Quota";
import { useRights } from "./rights";
import { tabOf } from "./live";
import { Link } from "./router";
import { shownState, StateMark } from "./RunParts";
import { remember, rememberedValue } from "./stored";
import { text } from "./text";

interface ComputersProps {
  all: Everything;
  compact: boolean;
  reload: () => Promise<void>;
}

export function Computers({ all, compact, reload }: ComputersProps) {
  const groups = groupsOf(all.devices);
  const [folded, setFolded] = useState(foldedGroups);
  const size = compact ? "compact" : undefined;
  const card = (device: Device) =>
    compact ? (
      <CompactCard key={device.id} device={device} all={all} reload={reload} />
    ) : (
      <DeviceCard key={device.id} device={device} all={all} reload={reload} />
    );
  if (!isGrouped(all.devices)) {
    return (
      <section className="devices" aria-labelledby="devices" data-size={size}>
        <h2 id="devices" className="unseen">
          {text("devices")}
        </h2>
        {groups.flatMap(({ devices }) => devices).map(card)}
      </section>
    );
  }
  return (
    <div className="groups">
      {groups.map((group, at) => {
        const key = keyOf(group);
        const isFolded = folded.includes(key);
        const name = group.name ?? text("look.group.none");
        const id = `group-${String(at)}`;
        return (
          <section key={key} aria-labelledby={`${id}-name`}>
            <h2 className="group-head">
              <button
                type="button"
                aria-expanded={!isFolded}
                aria-controls={id}
                onClick={() => {
                  const next = isFolded ? folded.filter((one) => one !== key) : [...folded, key];
                  remember("folded-groups", JSON.stringify(next));
                  setFolded(next);
                }}
              >
                <Icon name="unfold" />
                <span id={`${id}-name`}>{name}</span>
                <small>{text("look.group.count", { count: group.devices.length })}</small>
              </button>
            </h2>
            <div id={id} className="devices" data-size={size} hidden={isFolded}>
              {!isFolded && group.devices.map(card)}
            </div>
          </section>
        );
      })}
    </div>
  );
}

/** Those without a group have a key no group can have: none is empty. */
const keyOf = ({ name }: Group) => name ?? "";

function foldedGroups(): string[] {
  const stored = rememberedValue("folded-groups");
  return Array.isArray(stored)
    ? stored.filter((name): name is string => typeof name === "string")
    : [];
}

interface CardProps {
  device: Device;
  all: Everything;
  reload: () => Promise<void>;
}

function DeviceCard({ device, all, reload }: CardProps) {
  const { manage } = useRights();
  return (
    <section className="device card" aria-label={device.name}>
      <header>
        <LookIcon look={device.look} />
        <h3>
          <Link to={`/devices/${String(device.id)}`}>{device.name}</Link>
        </h3>
        <Presence device={device} nowMs={all.nowMs} />
        {all.jobs.some((job) => job.deviceId === device.id) && (
          <PauseMenu device={device} nowMs={all.nowMs} reload={reload} brief />
        )}
      </header>
      <Paused device={device} nowMs={all.nowMs} reload={reload} brief />
      {manage && <QuotaLine device={device} />}
      <JobList device={device} all={all} reload={reload} />
    </section>
  );
}

/** Only how its jobs stand; everything there is to do is a click away, on its own page. */
function CompactCard({ device, all, reload }: CardProps) {
  const { overview, nowMs } = all;
  const jobs = all.jobs.filter((job) => job.deviceId === device.id);
  return (
    <section className="device card" aria-label={device.name}>
      <header>
        <LookIcon look={device.look} />
        <h3>
          <Link to={`/devices/${String(device.id)}`}>{device.name}</Link>
        </h3>
        <Presence device={device} nowMs={nowMs} />
      </header>
      <Paused device={device} nowMs={nowMs} reload={reload} brief />
      {jobs.length === 0 ? (
        <p className="muted">{text("job.none")}</p>
      ) : (
        <ul className="brief-jobs">
          {jobs.map((job) => {
            const running = overview.running.find((run) => run.jobId === job.id);
            const run = running ?? overview.latest.find((latest) => latest.jobId === job.id);
            return (
              <li key={job.id}>
                <Link to={`/jobs/${String(job.id)}`}>{job.name}</Link>
                {run ? (
                  <span className="brief-state">
                    <StateMark state={shownState(run)} />
                    <small>
                      {running ? tabOf([running]) : ago(run.finishedAt ?? run.startedAt, nowMs)}
                    </small>
                  </span>
                ) : (
                  <small>{text("job.never")}</small>
                )}
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
