import { useCallback, useState, type SubmitEvent } from "react";

import { fetchDevices, type Answer, type Device, type ErrorCode, type Identity } from "./api";
import { isLocalHost } from "./address";
import { serverNow } from "./calendar";
import { ago, dateTime } from "./format";
import { Icon } from "./Icon";
import { PasswordDialog, useConfirming } from "./Identify";
import { joinAddress } from "./join";
import {
  addMember,
  changeMember,
  endSecondFactor,
  fetchMembers,
  inviteMember,
  lockMember,
  MAX_MEMBER_NAME_CHARS,
  removeMember,
  type Member,
  type MemberInvite,
  unlockMember,
} from "./people";
import { Link } from "./router";
import { text } from "./text";
import {
  Confirm,
  CopyButton,
  Dialog,
  ErrorText,
  Field,
  MoreMenu,
  Toggle,
  useSending,
  Waiting,
} from "./ui";
import { useLoaded } from "./useLoaded";

const REFRESH_MS = 10_000;

interface Known {
  members: Member[];
  devices: Device[];
  nowMs: number;
}

async function fetchKnown(): Promise<Answer<Known>> {
  const [members, devices] = await Promise.all([fetchMembers(), fetchDevices()]);
  if (!members.ok) return members;
  if (!devices.ok) return devices;
  return {
    ok: true,
    value: { members: members.value, devices: devices.value, nowMs: serverNow() },
  };
}

const QUESTIONS = ["lock", "unlock", "invite", "factor", "remove"] as const;

type Open =
  | { what: "add" }
  | { what: "change" | (typeof QUESTIONS)[number]; member: Member }
  | { what: "invited"; name: string; invite: MemberInvite };

/** Who may see and restore what, beside the admin. */
export function Members() {
  const { value, error, reload } = useLoaded(fetchKnown, REFRESH_MS);
  const [open, setOpen] = useState<Open | null>(null);
  const close = useCallback(() => {
    setOpen(null);
  }, []);
  const done = () => {
    close();
    void reload();
  };
  const invited = (name: string, invite: MemberInvite) => {
    setOpen({ what: "invited", name, invite });
    void reload();
  };
  return (
    <section className="settings card" aria-labelledby="members">
      <h3 id="members">
        <Icon name="people" />
        {text("members")}
      </h3>
      <p>{text("members.text")}</p>
      {!value && <Waiting error={error} retry={reload} />}
      {value && value.members.length > 0 && (
        <ul className="channels members">
          {value.members.map((member) => (
            <Row
              key={member.id}
              member={member}
              devices={value.devices}
              nowMs={value.nowMs}
              ask={(what) => {
                setOpen({ what, member });
              }}
            />
          ))}
        </ul>
      )}
      {value && (
        <div className="actions at-start">
          <button
            type="button"
            className="quiet"
            onClick={() => {
              setOpen({ what: "add" });
            }}
          >
            <Icon name="plus" />
            {text("members.add")}
          </button>
          <Link to="/activity" className="button quiet">
            <Icon name="runs" />
            {text("activity")}
          </Link>
        </div>
      )}
      {value && open?.what === "add" && (
        <Edit devices={value.devices} close={close} invited={invited} />
      )}
      {value && open?.what === "change" && (
        <Edit devices={value.devices} member={open.member} close={close} done={done} />
      )}
      {open && isQuestion(open) && (
        <Question {...open} invited={invited} done={done} close={close} />
      )}
      {open?.what === "invited" && <Invited name={open.name} invite={open.invite} close={close} />}
    </section>
  );
}

type Asked = Extract<Open, { member: Member }> & { what: (typeof QUESTIONS)[number] };

const isQuestion = (open: Open): open is Asked =>
  QUESTIONS.some((question) => question === open.what);

interface RowProps {
  member: Member;
  devices: Device[];
  nowMs: number;
  ask: (what: "change" | (typeof QUESTIONS)[number]) => void;
}

function Row({ member, devices, nowMs, ask }: RowProps) {
  const { name, state } = member;
  const given = devices.filter(({ id }) => member.devices.includes(id));
  const item = (what: Parameters<typeof ask>[0], label: string, danger = false) => (
    <button
      type="button"
      className={danger ? "plain danger-text" : "plain"}
      onClick={() => {
        ask(what);
      }}
    >
      {label}
    </button>
  );
  return (
    <li>
      <span className="channel-name">
        <strong>{name}</strong>
        <small>
          {given.length === 0
            ? text("members.no_devices")
            : given.map((device) => device.name).join(", ")}
        </small>
        <small>
          {stateText(member, nowMs)}
          {member.secondFactor && `, ${text("members.factor")}`}
        </small>
      </span>
      {state === "locked" && (
        <span className="presence" data-online="false">
          {text("members.locked")}
        </span>
      )}
      <MoreMenu label={text("members.more", { name })}>
        {item("change", text("edit"))}
        {item("invite", text("members.invite"))}
        {member.secondFactor && item("factor", text("members.factor.end"))}
        {state === "locked"
          ? item("unlock", text("members.unlock"))
          : item("lock", text("members.lock"))}
        {item("remove", text("remove"), true)}
      </MoreMenu>
    </li>
  );
}

function stateText({ state, invitedUntil, lastSeenAt }: Member, nowMs: number): string {
  if (state === "invited") {
    return invitedUntil !== null && invitedUntil * 1000 > nowMs
      ? text("members.invited", { when: dateTime(invitedUntil * 1000) })
      : text("members.invite_over");
  }
  return lastSeenAt === null
    ? text("members.never")
    : text("members.seen", { when: ago(lastSeenAt, nowMs) });
}

/** What an error means here: elsewhere the same codes speak of other things. */
function saidOfMember(error: ErrorCode): string | null {
  switch (error) {
    case "name":
      return text("members.error.name");
    case "too_many":
      return text("members.error.too_many");
    default:
      return null;
  }
}

interface EditProps {
  devices: Device[];
  /** Without one a new member is made. */
  member?: Member;
  close: () => void;
  done?: () => void;
  invited?: (name: string, invite: MemberInvite) => void;
}

function Edit({ devices, member, close, done, invited }: EditProps) {
  const [name, setName] = useState(member?.name ?? "");
  const [given, setGiven] = useState<ReadonlySet<number>>(new Set(member?.devices));
  const { sending, error, send } = useSending();
  const { confirming, question } = useConfirming();
  const said = error && saidOfMember(error);
  const submit = async (event: SubmitEvent) => {
    event.preventDefault();
    const settings = { name: name.trim(), devices: [...given].sort((one, other) => one - other) };
    if (member) {
      const answer = await send(() =>
        confirming((identity) => changeMember(member.id, settings, identity)),
      );
      if (answer?.ok) done?.();
      return;
    }
    const answer = await send(() => confirming((identity) => addMember(settings, identity)));
    if (answer?.ok) invited?.(settings.name, answer.value);
  };
  return (
    <Dialog title={member ? text("edit") : text("members.add")} close={close}>
      <form onSubmit={(event) => void submit(event)}>
        <Field
          label={text("name")}
          hint={text("members.name.hint")}
          value={name}
          change={setName}
          maxLength={MAX_MEMBER_NAME_CHARS}
          autoComplete="off"
          required
          autoFocus
        />
        <fieldset>
          <legend>{text("members.devices")}</legend>
          <p className={devices.length === 0 ? "muted" : "notice"}>
            {text(devices.length === 0 ? "members.devices.none" : "members.devices.hint")}
          </p>
          {devices.map((device) => (
            <Toggle
              key={device.id}
              label={device.name}
              hint={device.osVersion}
              checked={given.has(device.id)}
              change={(on) => {
                const next = new Set(given);
                if (on) next.add(device.id);
                else next.delete(device.id);
                setGiven(next);
              }}
            />
          ))}
        </fieldset>
        <div role="alert">
          {said === null ? <ErrorText error={error} /> : <p className="error">{said}</p>}
        </div>
        <div className="actions">
          <button type="button" className="quiet" onClick={close}>
            {text("cancel")}
          </button>
          <button type="submit" disabled={sending || name.trim() === ""}>
            {text(member ? "save" : "members.invite.make")}
          </button>
        </div>
      </form>
      {question}
    </Dialog>
  );
}

interface QuestionProps extends Asked {
  invited: (name: string, invite: MemberInvite) => void;
  done: () => void;
  close: () => void;
}

/** Says what happens then, before anything does. */
function Question({ what, member, invited, done, close }: QuestionProps) {
  const { id, name } = member;
  switch (what) {
    case "invite": {
      const request = async (identity: Identity) => {
        const answer = await inviteMember(id, identity);
        if (answer.ok) invited(name, answer.value);
        return answer;
      };
      // The invite takes the place of this question.
      return (
        <PasswordDialog
          title={text("members.invite.title", { name })}
          action={text("members.invite.make")}
          danger={member.state !== "invited"}
          request={request}
          close={close}
        >
          {text(member.state === "invited" ? "members.invite.again" : "members.invite.text")}
        </PasswordDialog>
      );
    }
    case "lock":
      return (
        <Confirm
          title={text("members.lock.title", { name })}
          action={text("members.lock")}
          request={() => lockMember(id)}
          done={done}
          close={close}
        >
          {text("members.lock.text")}
        </Confirm>
      );
    case "unlock":
      return (
        <PasswordDialog
          title={text("members.unlock.title", { name })}
          action={text("members.unlock")}
          request={(identity) => unlockMember(id, identity)}
          done={done}
          close={close}
        >
          {text("members.unlock.text")}
        </PasswordDialog>
      );
    case "factor":
      return (
        <PasswordDialog
          title={text("members.factor.title", { name })}
          action={text("switch_off")}
          danger
          request={(identity) => endSecondFactor(id, identity)}
          done={done}
          close={close}
        >
          {text("members.factor.text")}
        </PasswordDialog>
      );
    case "remove":
      return (
        <Confirm
          title={text("members.remove.title", { name })}
          action={text("remove")}
          request={() => removeMember(id)}
          done={done}
          close={close}
        >
          {text("members.remove.text")}
        </Confirm>
      );
  }
}

interface InvitedProps {
  name: string;
  invite: MemberInvite;
  close: () => void;
}

/** The link, this one time. */
function Invited({ name, invite, close }: InvitedProps) {
  const address = joinAddress(invite.code);
  return (
    <Dialog title={text("members.link", { name })}>
      <p>{text("members.link.text", { name })}</p>
      <pre className="command">{address}</pre>
      {isLocalHost(location.hostname) && <p className="notice">{text("members.link.local")}</p>}
      <p className="notice">
        {text("members.link.once", { when: dateTime(invite.expiresAt * 1000) })}
      </p>
      <div className="actions">
        <button type="button" className="quiet" onClick={close}>
          {text("close")}
        </button>
        <CopyButton value={address} />
      </div>
    </Dialog>
  );
}
