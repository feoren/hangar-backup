// The server's routes (docs/http-api.md). Answers come in as `unknown` and are checked here.

export interface Health {
  version: string;
  protocolVersion: number;
}

export function parseHealth(value: unknown): Health | null {
  if (typeof value !== "object" || value === null) return null;
  if (!("version" in value) || !("protocol_version" in value)) return null;
  const { version, protocol_version: protocolVersion } = value;
  return typeof version === "string" && typeof protocolVersion === "number"
    ? { version, protocolVersion }
    : null;
}

/** The server's health, or `null` when it does not answer properly. */
export async function fetchHealth(): Promise<Health | null> {
  try {
    const response = await fetch("/api/v1/health");
    return response.ok ? parseHealth(await response.json()) : null;
  } catch {
    return null;
  }
}
