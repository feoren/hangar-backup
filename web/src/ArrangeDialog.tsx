import { useState } from "react";

import { setLook, type Device } from "./api";
import { count } from "./format";
import { groupsOf, isGrouped, moved, positions } from "./look";
import { LookIcon } from "./LookDialog";
import { Moving } from "./Moving";
import { text } from "./text";
import { Dialog, ErrorText, useSending } from "./ui";

interface ArrangeDialogProps {
  devices: Device[];
  close: () => void;
  done: () => void;
}

/** The order of the groups and of the computers in them, stored with one button at the end. */
export function ArrangeDialog({ devices, close, done }: ArrangeDialogProps) {
  const [groups, setGroups] = useState(() => groupsOf(devices));
  const [said, setSaid] = useState("");
  const { sending, error, send } = useSending();
  const grouped = isGrouped(devices);
  const say = (name: string, at: number, all: number) => {
    setSaid(text("arrange.moved", { name, place: count(at + 1), all: count(all) }));
  };
  const save = async () => {
    const answer = await send(async () => {
      for (const { id, look } of positions(groups)) {
        const stored = await setLook(id, look);
        // What is stored by then can be stored again.
        if (!stored.ok) return stored;
      }
      return { ok: true, value: null };
    });
    if (answer?.ok) done();
  };
  return (
    <Dialog title={text("arrange")} close={close}>
      <p className="muted">{text("arrange.hint")}</p>
      <ul className="arrange">
        {groups.map((group, at) => {
          const name = group.name ?? text("look.group.none");
          return (
            <li key={group.name ?? ""}>
              {grouped && (
                <div className="arrange-line arrange-group">
                  <strong>{name}</strong>
                  <Moving
                    name={name}
                    isFirst={at === 0}
                    isLast={at === groups.length - 1}
                    move={(by) => {
                      setGroups(moved(groups, at, by));
                      say(name, at + by, groups.length);
                    }}
                  />
                </div>
              )}
              <ul>
                {group.devices.map((device, place) => (
                  <li key={device.id} className="arrange-line">
                    <LookIcon look={device.look} />
                    <span className="arrange-name">{device.name}</span>
                    <Moving
                      name={device.name}
                      isFirst={place === 0}
                      isLast={place === group.devices.length - 1}
                      move={(by) => {
                        const next = { ...group, devices: moved(group.devices, place, by) };
                        setGroups(groups.map((other) => (other === group ? next : other)));
                        say(device.name, place + by, group.devices.length);
                      }}
                    />
                  </li>
                ))}
              </ul>
            </li>
          );
        })}
      </ul>
      <p role="status" className="unseen">
        {said}
      </p>
      <div role="alert">
        <ErrorText error={error} />
      </div>
      <div className="actions">
        <button type="button" className="quiet" onClick={close}>
          {text("cancel")}
        </button>
        <button type="button" disabled={sending} onClick={() => void save()}>
          {text("save")}
        </button>
      </div>
    </Dialog>
  );
}
