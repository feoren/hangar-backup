// Several users and the lock period (ADR 0007, crates/hangar-backup-protocol/src/people.rs). Names
// are the server's.

import { get, nothing, query, send, withIdentity, type Identity } from "./api";
import { field, flag, list, number, oneOf, optional, text, type Check } from "./check";

// Members

export const MAX_MEMBER_NAME_CHARS = 40;

const MEMBER_STATES = ["invited", "active", "locked"] as const;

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

const member: Check<Member> = (value) => ({
  id: field(value, "id", number),
  name: field(value, "name", text),
  state: field(value, "state", oneOf(MEMBER_STATES)),
  devices: field(value, "devices", list(number)),
  secondFactor: field(value, "second_factor", flag),
  lastSeenAt: field(value, "last_seen_at", optional(number)),
  invitedUntil: field(value, "invited_until", optional(number)),
});

const memberInvite: Check<MemberInvite> = (value) => ({
  code: field(value, "code", text),
  expiresAt: field(value, "expires_at", number),
});

const of = (id: number) => `/members/${String(id)}`;

export const fetchMembers = () => get("/members", list(member));

/** Gives access, so the server asks for the password again. */
export const addMember = ({ name, devices }: MemberSettings, identity?: Identity) =>
  send("POST", "/members", { name, devices, ...withIdentity(identity) }, memberInvite);

/** The password is asked for only when they see more devices than before. */
export const changeMember = (id: number, { name, devices }: MemberSettings, identity?: Identity) =>
  send("PUT", of(id), { name, devices, ...withIdentity(identity) }, nothing);

export const removeMember = (id: number) => send("DELETE", of(id), {}, nothing);

/** Ends the password, the second factor and every session they have. */
export const inviteMember = (id: number, identity: Identity) =>
  send("POST", `${of(id)}/invite`, withIdentity(identity), memberInvite);

export const lockMember = (id: number) =>
  send("PUT", `${of(id)}/locked`, { locked: true }, nothing);

/** Lets somebody in again. */
export const unlockMember = (id: number, identity: Identity) =>
  send("PUT", `${of(id)}/locked`, { locked: false, ...withIdentity(identity) }, nothing);

/** The password and the code are those of the admin; the password of the member stays. */
export const endSecondFactor = (id: number, identity: Identity) =>
  send("POST", `${of(id)}/second-factor/disable`, withIdentity(identity), nothing);

/** Sets the password of whoever the code was made for, and signs them in. */
export const join = (code: string, password: string) =>
  send("POST", "/join", { code, password }, nothing);

// What was done

export const DEEDS = [
  "signed_in",
  "sign_in_failed",
  "code_missing",
  "password_changed",
  "second_factor_on",
  "second_factor_off",
  "downloaded",
  "restored",
  "member_added",
  "member_changed",
  "member_invited",
  "member_locked",
  "member_unlocked",
  "member_removed",
  "backups_deleted",
  "backup_released",
  "alarm_dismissed",
  "retention_shortened",
  "job_narrowed",
  "job_off",
  "job_deleted",
  "device_deleted",
  "device_detached",
  "device_paused",
  "quota_set",
  "notices_changed",
  "copy_changed",
  "copy_weakened",
  "check_changed",
  "lock_raised",
  "lock_lowering",
  "lock_lowering_withdrawn",
  "rescue_code",
  "rescue_session",
  "rescue_read",
  "rescue_restored",
  "rescue_failed",
  "rescue_ended",
] as const;
export type Deed = (typeof DEEDS)[number];

/** A boot stick is nobody who is signed in: somebody else than the admin may hold it. */
export const ACTORS = ["admin", "member", "stick"] as const;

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

const activity: Check<Activity> = (value) => ({
  id: field(value, "id", number),
  at: field(value, "at", number),
  role: field(value, "role", oneOf(ACTORS)),
  member: field(value, "member", optional(text)),
  deed: field(value, "deed", oneOf(DEEDS)),
  about: field(value, "about", optional(text)),
  count: field(value, "count", optional(number)),
  address: field(value, "address", optional(text)),
});

export const ACTIVITY_PER_PAGE = 50;

/** Newest first; `before` is the id of the last one that is known. */
export const fetchActivity = (before: number | null) =>
  get(`/activity${query({ before, limit: ACTIVITY_PER_PAGE })}`, list(activity));

// Lock period

export const MAX_LOCK_DAYS = 365;

export interface LockStatus {
  /** In force now; `null` when it is off. */
  days: number | null;
  /** What was asked for and waits until the present period has passed. */
  lowering: { days: number | null; from: number } | null;
  /** Backups that nobody can delete at the moment. */
  locked: number;
}

const lockStatus: Check<LockStatus> = (value) => ({
  days: field(value, "days", optional(number)),
  lowering: field(
    value,
    "lowering",
    optional((lowering) => ({
      days: field(lowering, "days", optional(number)),
      from: field(lowering, "from", number),
    })),
  ),
  locked: field(value, "locked", number),
});

export const fetchLock = () => get("/lock", lockStatus);

/** A longer period holds at once and cannot be taken back, so it asks for the password again. */
export const raiseLock = (days: number, identity: Identity) =>
  send("PUT", "/lock", { days, ...withIdentity(identity) }, lockStatus);

/** Asks for a shorter period, or none. */
export const lowerLock = (days: number | null) => send("PUT", "/lock", { days }, lockStatus);

export const withdrawLowering = () => send("DELETE", "/lock/lowering", {}, nothing);
