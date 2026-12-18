// The few signs of the interface, drawn with one line so they take the color of their text.

const PATHS = {
  overview: "M4 13h6V4H4ZM14 20h6v-9h-6ZM4 20h6v-3H4ZM14 7h6V4h-6Z",
  runs: "M4 5v5h5M4.6 10A8 8 0 1 1 4 13.5M12 8v4.5l3 1.8",
  settings: "M4 7h9M17 7h3M4 17h3M11 17h9M15 4.5v5M9 14.5v5",
  logout: "M14 4H6v16h8M10 12h10M16.5 8.5 20 12l-3.5 3.5",
  fold: "M4 5h16v14H4ZM9.5 5v14M16.5 9.5 14 12l2.5 2.5",
  unfold: "M4 5h16v14H4ZM9.5 5v14M14 9.5l2.5 2.5-2.5 2.5",
  news: "M12 3.5l2.2 5.3 5.3 2.2-5.3 2.2L12 18.5l-2.2-5.3L4.5 11l5.3-2.2ZM19 16.5v4M17 18.5h4",
  computer: "M4 5h16v11H4ZM9 20h6M12 16v4",
  plus: "M12 5v14M5 12h14",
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
