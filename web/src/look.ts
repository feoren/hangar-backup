// Computers by the groups somebody put them in, and the order both have. One number says it all:
// the position of a computer among all of them. A group stands where its first computer does.

import { PLAIN_LOOK, type Device, type DeviceLook } from "./api";
import { language } from "./text";

/** As in the protocol: the server refuses longer names. */
export const MAX_GROUP_CHARS = 40;

export interface Group {
  /** `null` for those without one. */
  name: string | null;
  devices: Device[];
}

const names = new Intl.Collator(language, { sensitivity: "base", numeric: true });

const firstOf = ({ devices }: Group) =>
  devices.reduce((first, { look }) => Math.min(first, look.position), Infinity);

/** In their order. Without any group it is a single one, with the computers as the server has them
 * as long as nobody ordered them. */
export function groupsOf(devices: Device[]): Group[] {
  const groups = new Map<string | null, Group>();
  // Sorting keeps the order of the server where the positions are the same.
  for (const device of [...devices].sort((one, other) => one.look.position - other.look.position)) {
    const { group: name } = device.look;
    const group = groups.get(name);
    if (group) group.devices.push(device);
    else groups.set(name, { name, devices: [device] });
  }
  return [...groups.values()].sort((one, other) => {
    const apart = firstOf(one) - firstOf(other);
    if (apart !== 0) return apart;
    if (one.name === null || other.name === null) return one.name === null ? 1 : -1;
    return names.compare(one.name, other.name);
  });
}

export const isGrouped = (devices: Device[]) => devices.some(({ look }) => look.group !== null);

/** What has to be stored for the computers to stand in this order. The last one is at zero, where
 * a new computer begins: so it comes at the end and not before all the others. */
export function positions(groups: Group[]): { id: number; look: DeviceLook }[] {
  const devices = groups.flatMap((group) => group.devices);
  return devices
    .map(({ id, look }, at) => ({
      id,
      look: { ...look, position: at + 1 - devices.length },
      old: look.position,
    }))
    .filter(({ look, old }) => look.position !== old)
    .map(({ id, look }) => ({ id, look }));
}

/** Where a computer stands that comes into a group: with the last ones there, so the group itself
 * stays where it is. */
export function positionIn(device: Device, devices: Device[], group: string | null): number {
  if (device.look.group === group) return device.look.position;
  const others = devices.filter(({ id, look }) => id !== device.id && look.group === group);
  return others.length === 0
    ? PLAIN_LOOK.position
    : Math.max(...others.map(({ look }) => look.position));
}

/** The groups there are, each once, in the order of the overview. */
export const groupNames = (devices: Device[]) =>
  groupsOf(devices).flatMap(({ name }) => (name === null ? [] : [name]));

/** What was typed as a group: none for nothing, and an existing one also in other letters. */
export function groupTyped(typed: string, known: string[]): string | null {
  const name = typed.trim().replace(/\s+/g, " ");
  if (name === "") return null;
  return known.find((other) => names.compare(other, name) === 0) ?? name;
}

/** The same list with two of its items in each other's place. */
export const swapped = <T>(items: readonly T[], one: T, other: T): T[] =>
  items.map((item) => (item === one ? other : item === other ? one : item));

/** The same list with one of its items a place further up or down. */
export function moved<T>(items: T[], at: number, by: 1 | -1): T[] {
  const [one, other] = [items[at], items[at + by]];
  if (one === undefined || other === undefined) return items;
  return items.map((item, index) => (index === at ? other : index === at + by ? one : item));
}
