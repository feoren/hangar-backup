import { useCallback, useEffect, useState } from "react";

import { fetchDevices, invite, type Device } from "./api";
import { dateTime } from "./format";
import { navigate } from "./router";
import { text } from "./text";
import { CopyButton, Dialog, Waiting } from "./ui";
import { useLoaded } from "./useLoaded";

/** Names the computer itself, so no other one finds the server there. */
const isLocal = (invite: string) => /^(localhost|127\..*|\[::1\])$/.test(new URL(invite).hostname);

interface AddDeviceProps {
  known: Device[];
  close: () => void;
  reload: () => Promise<void>;
}

/** Shows the invite and waits for the device that uses it. */
export function AddDevice({ known, close, reload }: AddDeviceProps) {
  const enrollment = useLoaded(invite, null);
  const devices = useLoaded(fetchDevices, 2000);
  const [before] = useState(() => new Set(known.map((device) => device.id)));
  const added = devices.value?.find((device) => !before.has(device.id));

  const open = useCallback(
    (device: Device) => {
      close();
      navigate(`/devices/${String(device.id)}/new-job`);
    },
    [close],
  );
  useEffect(() => {
    if (added) void reload();
  }, [added, reload]);

  const { value, error } = enrollment;
  const command = value && `hangar-backup-agent connect "${value.invite}"`;
  return (
    <Dialog title={text("device.add")} close={close} wide>
      {added ? (
        <>
          <p role="status">{text("device.added", { name: added.name })}</p>
          <div className="actions">
            <button type="button" className="quiet" onClick={close}>
              {text("close")}
            </button>
            <button
              type="button"
              onClick={() => {
                open(added);
              }}
            >
              {text("job.new")}
            </button>
          </div>
        </>
      ) : (
        <>
          {value && command !== undefined ? (
            <>
              <p>{text("invite.run")}</p>
              <pre className="command">{command}</pre>
              <pre className="command">hangar-backup-agent run</pre>
              {isLocal(value.invite) && <p className="notice">{text("invite.local")}</p>}
              <p className="muted">
                {text("invite.expires", { when: dateTime(value.expiresAt * 1000) })}
              </p>
              <p role="status" className="muted">
                {text("invite.waiting")}
              </p>
            </>
          ) : (
            <Waiting error={error} retry={enrollment.reload} />
          )}
          <div className="actions">
            <button type="button" className="quiet" onClick={close}>
              {text("close")}
            </button>
            {command !== undefined && <CopyButton value={command} />}
          </div>
        </>
      )}
    </Dialog>
  );
}
