// The few signs of the interface, drawn with one line so they take the color of their text.

const PATHS = {
  overview: "M4 13h6V4H4ZM14 20h6v-9h-6ZM4 20h6v-3H4ZM14 7h6V4h-6Z",
  runs: "M4 5v5h5M4.6 10A8 8 0 1 1 4 13.5M12 8v4.5l3 1.8",
  search: "M10.5 4a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13ZM15.3 15.3 20 20",
  settings: "M4 7h9M17 7h3M4 17h3M11 17h9M15 4.5v5M9 14.5v5",
  logout: "M14 4H6v16h8M10 12h10M16.5 8.5 20 12l-3.5 3.5",
  statistics: "M4 20h16M7.5 16v-4.5M12 16V5M16.5 16V9",
  bell: "M6 16.5V11a6 6 0 0 1 12 0v5.5l1.5 1.5h-15ZM10 20.5h4",
  check: "M12 3.5 19 6v6c0 4.2-2.9 7-7 8.5C7.9 19 5 16.2 5 12V6ZM9 12l2.2 2.2L15.2 10",
  second: "M9 8.5h10.5V19H9ZM15 8.5V5H4.5v10.5H9",
  lock: "M6 11h12v9H6ZM8.5 11V8a3.5 3.5 0 0 1 7 0v3M12 14.5v2",
  keep: "M7 4h10v16.5l-5-3.8-5 3.8Z",
  remove: "M5 7h14M10 4h4M7 7l.8 13h8.4L17 7M10.5 10.5v6M13.5 10.5v6",
  warning: "M12 4 21 19.5H3ZM12 10v4.5M12 17v.2",
  versions: "M12 8v4.5l3 1.8M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16Z",
  mail: "M4 6h16v12H4ZM4.5 7l7.5 6 7.5-6",
  phone: "M7.5 3.5h9v17h-9ZM11 17.5h2",
  link: "M10 14a4 4 0 0 0 5.7 0l3-3A4 4 0 0 0 13 5.3l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3A4 4 0 0 0 11 18.7l1-1",
  news: "M12 3.5l2.2 5.3 5.3 2.2-5.3 2.2L12 18.5l-2.2-5.3L4.5 11l5.3-2.2ZM19 16.5v4M17 18.5h4",
  computer: "M4 5h16v11H4ZM9 20h6M12 16v4",
  laptop: "M6 5.5h12v9.5H6ZM3 18.5h18M6 15l-3 3.5M18 15l3 3.5",
  server: "M5 4.5h14v6.5H5ZM5 13h14v6.5H5ZM8 7.7v.1M8 16.2v.1M11.5 7.8H16M11.5 16.3H16",
  home: "M4 11.5 12 4.5l8 7M6 10v9.5h12V10M10 19.5V14h4v5.5",
  work: "M4 8h16v11H4ZM9 8V5h6v3M4 12.5h16M12 11.5v2",
  game: "M8 8h8a5 5 0 0 1 4.7 6.6c-.7 2-2.9 2.3-4.2.8L15 14H9l-1.5 1.4c-1.3 1.5-3.5 1.2-4.2-.8A5 5 0 0 1 8 8ZM8.5 9.8v3M7 11.3h3M15 10.3v.1M16.8 12v.1",
  media: "M4 5h16v14H4ZM10 9v6l5-3Z",
  up: "M12 19V5.5M6.5 11 12 5.5l5.5 5.5",
  down: "M12 5v13.5M6.5 13l5.5 5.5 5.5-5.5",
  unfold: "M7 10l5 5 5-5",
  view: "M4 4.5h16v5.5H4ZM4 13.5h7v6H4ZM14.5 13.5H20v6h-5.5Z",
  people:
    "M9 5a3.2 3.2 0 1 0 0 6.4A3.2 3.2 0 0 0 9 5ZM3.5 19a5.5 5.5 0 0 1 11 0ZM15.5 5.4a3.2 3.2 0 0 1 0 5.6M17 13.9a5.5 5.5 0 0 1 3.5 5.1",
  plus: "M12 5v14M5 12h14",
  pause: "M9 6v12M15 6v12",
  update: "M12 15.5V4.5M7.5 9 12 4.5 16.5 9M5 19.5h14",
  more: "M5.5 12a1 1 0 1 0 2 0 1 1 0 1 0-2 0ZM11 12a1 1 0 1 0 2 0 1 1 0 1 0-2 0ZM16.5 12a1 1 0 1 0 2 0 1 1 0 1 0-2 0Z",
  folder: "M3.5 6.5a1 1 0 0 1 1-1h4.7l2 2.2h8.3a1 1 0 0 1 1 1v9.8a1 1 0 0 1-1 1h-15a1 1 0 0 1-1-1Z",
  file: "M6 3.5h8l4.5 4.5v12.5H6ZM13.5 3.5v5h5",
  key: "M7.5 8.5a3.5 3.5 0 1 0 0 7 3.5 3.5 0 0 0 0-7ZM11 12h9M17 12v3M20 12v2.5",
  restore: "M4 5v5h5M4.6 10A8 8 0 1 1 4 13.5",
  calendar: "M5 6h14v14H5ZM5 10h14M9 3.5V7M15 3.5V7",
  moon: "M19.5 14.5A8 8 0 0 1 9.5 4.5a8 8 0 1 0 10 10Z",
  sun: "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8ZM12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4",
} as const;

export type IconName = keyof typeof PATHS;

export function Icon({ name }: { name: IconName }) {
  return (
    <svg className="icon" viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
      <path d={PATHS[name]} />
    </svg>
  );
}
