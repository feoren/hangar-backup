// The events a notice is written for, in the few groups somebody thinks in.

import { NOTICE_EVENTS, type NoticeEvent } from "./watch";

export const NOTICE_GROUPS = ["backups", "server", "access"] as const;
export type NoticeGroup = (typeof NOTICE_GROUPS)[number];

/** Where somebody looks for each of them. */
const GROUP_OF: Record<NoticeEvent, NoticeGroup> = {
  backup_failed: "backups",
  backup_gaps: "backups",
  backup_overdue: "backups",
  mass_change: "backups",
  store_damaged: "server",
  copy_failed: "server",
  disk_low: "server",
  trial_failed: "backups",
  quota_near: "server",
  folder_empty: "backups",
  nothing_new: "backups",
  server_update: "server",
  drill_due: "server",
  lock_raised: "server",
  lock_lowering: "server",
  clock_jumped: "server",
  rescue_code: "access",
  rescue_used: "access",
  password_known: "access",
  member_added: "access",
  backups_deleted: "backups",
  copy_weakened: "server",
  backups_weakened: "backups",
  member_access: "access",
  device_added: "access",
  trials_off: "server",
  passkey_added: "access",
  share_created: "access",
};

export const eventsOf = (group: NoticeGroup): NoticeEvent[] =>
  NOTICE_EVENTS.filter((event) => GROUP_OF[event] === group);
