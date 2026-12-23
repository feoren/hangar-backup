import { useMemo } from "react";

import { qrCode } from "./qr";

/** Modules left white around the code, as readers need them. */
const EDGE = 4;

/** Dark on white in both views: many apps do not read it the other way round. */
export function QrCode({ value, label }: { value: string; label: string }) {
  const rows = useMemo(() => qrCode(value), [value]);
  const size = String(rows.length + 2 * EDGE);
  const path = rows
    .flatMap((row, y) =>
      row.map((dark, x) => (dark ? `M${String(x + EDGE)} ${String(y + EDGE)}h1v1h-1z` : "")),
    )
    .join("");
  return (
    <svg className="qr" viewBox={`0 0 ${size} ${size}`} role="img" aria-label={label}>
      <path d={path} />
    </svg>
  );
}
