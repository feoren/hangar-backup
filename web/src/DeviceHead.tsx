// What stands above every part of a computer's page: its name, whether it is there, and the parts.

import type { ReactNode } from "react";

import type { Device } from "./api";
import { LookIcon } from "./LookDialog";
import { Presence } from "./Overview";
import { useRights } from "./rights";
import { deviceSettingsAddress, Link, searchAddress } from "./router";
import { text } from "./text";
import { belowOverview } from "./trail";
import { PageTitle } from "./ui";

type DevicePart = "jobs" | "files" | "settings";

interface DeviceHeadProps {
  device: Device;
  part: DevicePart;
  nowMs: number;
  children?: ReactNode;
}

export function DeviceHead({ device, part, nowMs, children }: DeviceHeadProps) {
  const { manage } = useRights();
  const { look, id } = device;
  const isStyled = look.color !== "none" || look.icon !== "computer";
  const parts = [
    { part: "jobs", to: `/devices/${String(id)}`, name: text("jobs") },
    { part: "files", to: searchAddress(id, ""), name: text("nav.files") },
    {
      part: "settings",
      to: deviceSettingsAddress(id),
      // A member can only read what kind of computer it is.
      name: text(manage ? "nav.settings" : "device.about"),
    },
  ] as const;
  return (
    <>
      <PageTitle
        title={device.name}
        part={parts.find((one) => one.part === part)?.name ?? ""}
        trail={belowOverview()}
      >
        {children}
      </PageTitle>
      <p className="subtitle">
        {isStyled && <LookIcon look={look} />}
        {look.group !== null && <span>{look.group}</span>}
        <Presence device={device} nowMs={nowMs} />
      </p>
      <nav className="page-tabs" aria-label={text("device.parts")}>
        {parts.map((one) => (
          <Link key={one.part} to={one.to} current={one.part === part}>
            {one.name}
          </Link>
        ))}
      </nav>
    </>
  );
}
