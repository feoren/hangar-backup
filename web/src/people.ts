// Several users and the lock period (ADR 0007, crates/hangar-backup-protocol/src/people.rs). Names
// are the server's.

import { get, nothing, query, send, signIn, withIdentity, type Identity, type Shown } from "./api";
import { flag, list, number, object, oneOf, optional, text } from "./check";
import * as wire from "./wire";

// Members

export const MAX_MEMBER_NAME_CHARS = wire.MAX_MEMBER_NAME_CHARS;

const MEMBER_STATES = wire.MemberState;

export interface MemberSettings {
  name: string;
  /** The devices given to them. */
  devices: number[];
}

export interface Member extends MemberSettings {
  id: number;
  state: (typeof MEMBER_STATES)[number];
  secondFactor: boolean;
  lastSeenAt: number | null;
  /** While an invite is open. */
  invitedUntil: number | null;
}

/** The code is answered just once. It belongs into the link and nowhere else. */
export interface MemberInvite {
  code: string;
  expiresAt: number;
}

const member = object<wire.Member, Member>((value) => ({
  id: value("id", number),
  name: value("name", text),
  state: value("state", oneOf(MEMBER_STATES)),
  devices: value("devices", list(number)),
  secondFactor: value("second_factor", flag),
  lastSeenAt: value("last_seen_at", optional(number)),
  invitedUntil: value("invited_until", optional(number)),
}));

const memberInvite = object<wire.MemberInvite, MemberInvite>((value) => ({
  code: value("code", text),
  expiresAt: value("expires_at", number),
}));

const of = (id: number) => `/members/${String(id)}`;

export const fetchMembers = () => get("/members", list(member));

/** Gives access, so the server asks for the password again. */
export const addMember = ({ name, devices }: MemberSettings, identity?: Identity) =>
  send(
    "POST",
    "/members",
    { name, devices, ...withIdentity(identity) } satisfies wire.MemberSettings & Shown,
    memberInvite,
  );

/** The password is asked for only when they see more devices than before. */
export const changeMember = (id: number, { name, devices }: MemberSettings, identity?: Identity) =>
  send(
    "PUT",
    of(id),
    { name, devices, ...withIdentity(identity) } satisfies wire.MemberSettings & Shown,
    nothing,
  );

export const removeMember = (id: number) => send("DELETE", of(id), {}, nothing);

/** Ends the password, the second factor and every session they have. */
export const inviteMember = (id: number, identity: Identity) =>
  send("POST", `${of(id)}/invite`, withIdentity(identity), memberInvite);

export const lockMember = (id: number) =>
  send("PUT", `${of(id)}/locked`, { locked: true } satisfies wire.MemberLock, nothing);

/** Lets somebody in again. */
export const unlockMember = (id: number, identity: Identity) =>
  send(
    "PUT",
    `${of(id)}/locked`,
    { locked: false, ...withIdentity(identity) } satisfies wire.MemberLock & Shown,
    nothing,
  );

/** The password and the code are those of the admin; the password of the member stays. */
export const endSecondFactor = (id: number, identity: Identity) =>
  send("POST", `${of(id)}/second-factor/disable`, withIdentity(identity), nothing);

/** Sets the password of whoever the code was made for, and signs them in. */
export const join = (code: string, password: string) =>
  signIn("/join", { code, password } satisfies wire.JoinRequest);

// What was done

export const DEEDS = wire.Deed;
export type Deed = (typeof DEEDS)[number];

/** A boot stick is nobody who is signed in: somebody else than the admin may hold it. */
export const ACTORS = wire.Actor;

export interface Activity {
  id: number;
  at: number;
  role: (typeof ACTORS)[number];
  /** As the member was called then; `null` for the admin and a boot stick, and for a sign-in with a
   * name nobody has. */
  member: string | null;
  deed: Deed;
  /** The device, job or member it was done to, as it was called then. */
  about: string | null;
  /** How many, for deleted backups; the wrong codes after the right password, `null` when none
   * came; how often within the hour, for what a member did again. */
  count: number | null;
  /** Where a boot stick used its code from. */
  address: string | null;
}

const activity = object<wire.Activity, Activity>((value) => ({
  id: value("id", number),
  at: value("at", number),
  role: value("role", oneOf(ACTORS)),
  member: value("member", optional(text)),
  deed: value("deed", oneOf(DEEDS)),
  about: value("about", optional(text)),
  count: value("count", optional(number)),
  address: value("address", optional(text)),
}));

export const ACTIVITY_PER_PAGE = 50;

/** Newest first; `before` is the id of the last one that is known. */
export const fetchActivity = (before: number | null) =>
  get(`/activity${query({ before, limit: ACTIVITY_PER_PAGE })}`, list(activity));

// Lock period

export const MAX_LOCK_DAYS = wire.MAX_LOCK_DAYS;

export interface LockLowering {
  days: number | null;
  from: number;
}

export interface LockStatus {
  /** In force now; `null` when it is off. */
  days: number | null;
  /** What was asked for and waits until the present period has passed. */
  lowering: LockLowering | null;
  /** Backups that nobody can delete at the moment. */
  locked: number;
}

const lockStatus = object<wire.LockStatus, LockStatus>((value) => ({
  days: value("days", optional(number)),
  lowering: value(
    "lowering",
    optional(
      object<wire.LockLowering, LockLowering>((lowering) => ({
        days: lowering("days", optional(number)),
        from: lowering("from", number),
      })),
    ),
  ),
  locked: value("locked", number),
}));

export const fetchLock = () => get("/lock", lockStatus);

/** A longer period holds at once and cannot be taken back, so it asks for the password again. */
export const raiseLock = (days: number, identity: Identity) =>
  send("PUT", "/lock", { days, ...withIdentity(identity) } satisfies wire.LockRequest, lockStatus);

/** Asks for a shorter period, or none. */
export const lowerLock = (days: number | null) =>
  send("PUT", "/lock", { days } satisfies wire.LockRequest, lockStatus);

export const withdrawLowering = () => send("DELETE", "/lock/lowering", {}, nothing);
