// The signs of browsing and restoring, drawn with one line like those in `Icon.tsx`, so they take
// the color of their text.

const PATHS = {
  directory:
    "M3.5 6.5a1 1 0 0 1 1-1h4.7l2 2.2h8.3a1 1 0 0 1 1 1v9.8a1 1 0 0 1-1 1h-15a1 1 0 0 1-1-1Z",
  file: "M6 3.5h8l4.5 4.5v12.5H6ZM13.5 3.5v5h5",
  symlink: "M6 3.5h8l4.5 4.5v12.5H6ZM13.5 3.5v5h5M9.5 16.5l4.5-4.5M10.5 12h3.5v3.5",
  download: "M12 4v11M7.5 10.5 12 15l4.5-4.5M5 19.5h14",
  search: "M10.5 4a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13ZM15.3 15.3 20 20",
  older: "M14.5 6 8.5 12l6 6",
  newer: "M9.5 6l6 6-6 6",
  restore: "M4 5v5h5M4.6 10A8 8 0 1 1 4 13.5",
  zip: "M3.5 6.5a1 1 0 0 1 1-1h4.7l2 2.2h8.3a1 1 0 0 1 1 1v9.8a1 1 0 0 1-1 1h-15a1 1 0 0 1-1-1ZM12 10.5v5M9.8 13.4 12 15.6l2.2-2.2",
  compare: "M9 4.5v15M5.5 8 9 4.5 12.5 8M15 19.5v-15M11.5 16l3.5 3.5 3.5-3.5",
  share:
    "M12 14.5V3.5M8.5 7 12 3.5 15.5 7M8 10.5H6a1 1 0 0 0-1 1v8a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-8a1 1 0 0 0-1-1h-2",
  close: "M6.5 6.5l11 11M17.5 6.5l-11 11",
} as const;

export type FileIconName = keyof typeof PATHS;

export function FileIcon({ name, size = 20 }: { name: FileIconName; size?: number }) {
  return (
    <svg className="icon" viewBox="0 0 24 24" width={size} height={size} aria-hidden="true">
      <path d={PATHS[name]} />
    </svg>
  );
}
