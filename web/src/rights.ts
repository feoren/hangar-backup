// What whoever is signed in may do. The one place that knows the difference between the admin and a
// member (ADR 0007): everything else asks for a right by its name and never for the role. The
// server decides; this only keeps the interface from showing and asking what it would refuse.

import { createContext, useContext } from "react";

import type { SessionInfo } from "./api";
import type { Route } from "./router";

export type Role = NonNullable<SessionInfo["role"]>;

export interface Rights {
  /** Changes computers, jobs, backups and the server, and sees how the server stands. */
  manage: boolean;
  /**
   * Restores to any computer and folder, and looks into the folders of a computer. Without it only
   * on the computer the backup is from: to the place a file came from, or into the folders that are
   * backed up there.
   */
  restoreAnywhere: boolean;
  /** Whether there is a page for this address. */
  opens: (page: Route["page"]) => boolean;
}

const MEMBER_PAGES: readonly Route["page"][] = [
  "overview",
  "device",
  "device_settings",
  "job",
  "runs",
  "run",
  "restore",
  "snapshot",
  "versions",
  "at",
  "changes",
  "search",
  "find",
  "settings",
];

const RIGHTS: Record<Role, Rights> = {
  admin: { manage: true, restoreAnywhere: true, opens: () => true },
  member: {
    manage: false,
    restoreAnywhere: false,
    opens: (page) => MEMBER_PAGES.includes(page),
  },
};

export const rightsOf = (role: Role): Rights => RIGHTS[role];

export const RightsContext = createContext<Rights>(RIGHTS.admin);

export const useRights = () => useContext(RightsContext);
