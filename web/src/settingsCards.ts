// Which cards the settings have, and what finds each of them. The settings show them, and the quick
// search and the links from other pages lead to them.

import type { MessageKey } from "./i18n";
import type { IconName } from "./Icon";
import type { Rights } from "./rights";
import { settingsAddress, type SettingsTab } from "./router";

export interface SettingsTabInfo {
  tab: SettingsTab;
  title: MessageKey;
  icon: IconName;
  /** Its cards are about the server, so a member has none of them. */
  ofServer: boolean;
}

export const TABS: readonly SettingsTabInfo[] = [
  { tab: "told", title: "settings.told", icon: "bell", ofServer: true },
  { tab: "safe", title: "settings.safe", icon: "check", ofServer: true },
  { tab: "people", title: "settings.people", icon: "people", ofServer: true },
  { tab: "access", title: "settings.access", icon: "lock", ofServer: false },
];

interface CardShape {
  id: string;
  tab: SettingsTab;
  title: MessageKey;
  /** What finds it beside its title. */
  words: readonly MessageKey[];
}

/** In the order they are shown. A new one needs an entry here and its view in `Settings.tsx`. */
const CARDS = [
  {
    id: "notices",
    tab: "told",
    title: "notices",
    words: ["notices.text", "notices.mail", "notices.ntfy", "notices.webhook", "weekly"],
  },
  {
    id: "server-update",
    tab: "told",
    title: "server_update",
    words: ["server_update.look", "server_update.look.hint"],
  },
  { id: "key", tab: "safe", title: "key", words: ["key.text", "emergency"] },
  { id: "check", tab: "safe", title: "check", words: ["check.text"] },
  { id: "trials", tab: "safe", title: "trials", words: ["trials.trouble"] },
  {
    id: "copy",
    tab: "safe",
    title: "copy2",
    words: ["copy2.text", "copy2.folder", "copy2.folder.hint", "copy2.bucket"],
  },
  { id: "lock-period", tab: "safe", title: "lock", words: ["lock.text"] },
  { id: "drill", tab: "safe", title: "drill", words: ["drill.text", "drill.plan"] },
  {
    id: "members",
    tab: "people",
    title: "members",
    words: ["members.text", "members.invite", "activity"],
  },
  { id: "shares", tab: "people", title: "shares", words: ["shares.text"] },
  { id: "second-factor", tab: "access", title: "factor", words: ["factor.text", "factor.codes"] },
  { id: "passkeys", tab: "access", title: "passkeys", words: ["passkeys.text", "passkey.login"] },
  {
    id: "password",
    tab: "access",
    title: "password.label",
    words: ["password.change", "login.submit"],
  },
] as const satisfies readonly CardShape[];

export type SettingsCard = (typeof CARDS)[number];
export type SettingsCardId = SettingsCard["id"];

/** The tabs there are for whoever is signed in. */
export const tabsFor = ({ manage }: Rights) => TABS.filter(({ ofServer }) => manage || !ofServer);

export const cardsOn = (tab: SettingsTab): SettingsCard[] =>
  CARDS.filter((card) => card.tab === tab);

/** Where a card is, to go right to it. */
export function cardAddress(id: SettingsCardId): string {
  const card = CARDS.find((one) => one.id === id);
  return card ? settingsAddress(card.tab, id) : "/settings";
}
