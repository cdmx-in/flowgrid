// A small set of stroke icons, drawn for Flowgrid. They take the colour of the text around them.
// Keyed by the names the server uses for its actions (see `Icon` in src/server/audit/types.rs),
// and by the few the pages need for themselves. A name that is not here is drawn as a circle.
import "./auditlog.css";

const PATHS: Record<string, string> = {
  "user": "M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8ZM4 20c0-4 3.6-6 8-6s8 2 8 6",
  "user_plus": "M10 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8ZM3 20c0-4 3-6 7-6s7 2 7 6M19 8v6M16 11h6",
  "user_off": "M10 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8ZM3 20c0-4 3-6 7-6s7 2 7 6M17 8l5 5M22 8l-5 5",
  "users": "M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7ZM2 20c0-3.5 3-5.5 7-5.5s7 2 7 5.5M16 4.5a3.5 3.5 0 0 1 0 6.5M18 14.8c2.2.5 4 2 4 5.2",
  "shield": "M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6l8-3Z",
  "shield_alert": "M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6l8-3ZM12 8v5M12 16v.5",
  "shield_check": "M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6l8-3ZM8.5 12l2.5 2.5L15.5 9.5",
  "key": "M7.5 14.5a4 4 0 1 0 0-8 4 4 0 0 0 0 8ZM10.5 11.5H21M18 11.5v3M21 11.5v2",
  "lock": "M6 11h12v9H6zM8 11V8a4 4 0 0 1 8 0v3",
  "log_in": "M15 4h4v16h-4M10 8l4 4-4 4M14 12H4",
  "log_out": "M9 4H5v16h4M14 8l4 4-4 4M18 12H8",
  "folder": "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  "folder_plus": "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM12 10.5v5M9.5 13h5",
  "file_code": "M6 3h8l4 4v14H6zM14 3v4h4M10 12l-2 2 2 2M14 12l2 2-2 2",
  "settings": "M4 7h10M18 7h2M4 17h2M10 17h10M16 5v4M8 15v4",
  "server": "M4 4h16v6H4zM4 14h16v6H4zM8 7h.01M8 17h.01",
  "pause": "M8 5v14M16 5v14",
  "play": "M8 5l11 7-11 7z",
  "ban": "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM5.6 5.6l12.8 12.8",
  "rocket": "M12 3c3 2 5 5 5 9l-2 3H9l-2-3c0-4 2-7 5-9ZM9 15l-2 4 3-1M15 15l2 4-3-1M12 9h.01",
  "check_circle": "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM8 12.5l3 3 5-6",
  "x_circle": "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM9 9l6 6M15 9l-6 6",
  "sparkle": "M11 3l1.8 5.2L18 10l-5.2 1.8L11 17l-1.8-5.2L4 10l5.2-1.8zM18 15l.9 2.1L21 18l-2.1.9L18 21l-.9-2.1L15 18l2.1-.9z",
  "clock": "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM12 7v5l3 2",
  "alert_triangle": "M12 4l9 16H3zM12 10v4M12 17v.5",
  "info": "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM12 11v5M12 8v.5",
  "plug": "M9 3v5M15 3v5M6 8h12v3a6 6 0 0 1-12 0zM12 17v4",
  "github": "M6 4v12M6 16a2 2 0 1 0 0 4 2 2 0 0 0 0-4ZM18 8a2 2 0 1 0 0-4 2 2 0 0 0 0 4ZM18 8c0 5-6 4-12 8",
  "download": "M12 4v11M7 11l5 5 5-5M5 20h14",
  "eye": "M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12ZM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6Z",
  "refresh": "M20 11a8 8 0 0 0-14-4M4 4v4h4M4 13a8 8 0 0 0 14 4M20 20v-4h-4",
  "activity": "M3 12h4l3-8 4 16 3-8h4",
  "hash": "M5 9h14M5 15h14M10 4L8 20M16 4l-2 16",
  "history": "M3 12a9 9 0 1 0 3-6.7M3 4v5h5M12 8v4l3 2",
  "wifi": "M2 9a15 15 0 0 1 20 0M5 12.5a10 10 0 0 1 14 0M8.5 16a5 5 0 0 1 7 0M12 19.5h.01",
  "wifi_off": "M2 9a15 15 0 0 1 20 0M5 12.5a10 10 0 0 1 14 0M8.5 16a5 5 0 0 1 7 0M12 19.5h.01M3 3l18 18",
  "trash": "M4 7h16M10 4h4M6 7l1 13h10l1-13M10 11v6M14 11v6",
  "circle": "M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16Z",
  "scissors": "M6 9a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5ZM6 20a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5ZM8 8.5L20 18M8 15.5L20 6",
  "skip": "M5 5l8 7-8 7zM14 5l6 7-6 7",
  // For the pages themselves.
  "search": "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14ZM20 20l-4-4",
  "x": "M6 6l12 12M18 6L6 18",
  "chevron_left": "M15 5l-7 7 7 7",
  "chevron_right": "M9 5l7 7-7 7",
  "chevron_down": "M5 9l7 7 7-7",
  "chevron_up": "M5 15l7-7 7 7",
  "arrow_up": "M12 19V5M6 11l6-6 6 6",
  "arrow_down": "M12 5v14M6 13l6 6 6-6",
  "calendar": "M5 6h14v14H5zM5 10h14M9 3v4M15 3v4",
  "copy": "M9 9h11v11H9zM5 15V4h11",
  "columns": "M4 5h16v14H4zM9 5v14M15 5v14",
  "rows": "M4 6h16M4 12h16M4 18h16",
  "rows_compact": "M4 4h16M4 8h16M4 12h16M4 16h16M4 20h16",
  "filter": "M4 5h16l-6 8v6l-4-2v-4z",
  "external": "M14 4h6v6M20 4l-9 9M18 14v5H5V6h5",
  "check": "M5 12.5l4.5 4.5L19 7",
  "minus": "M6 12h12",
  "plus": "M12 6v12M6 12h12",
  "link": "M10 14a4 4 0 0 0 5.6 0l3-3a4 4 0 0 0-5.6-5.6l-1 1M14 10a4 4 0 0 0-5.6 0l-3 3a4 4 0 0 0 5.6 5.6l1-1",
  "tools": "M14 6a4 4 0 0 0 5 5l-9 9a2.1 2.1 0 0 1-3-3l9-9a4 4 0 0 0-2-2Z",
  // The detail pages (entity-ui.tsx).
  "pencil": "M4 20l4-1 11-11-3-3L5 16l-1 4zM14 6l3 3",
  "tag": "M3 12V4h8l10 10-8 8L3 12ZM7.5 8.5h.01",
  "gauge": "M4 17a8 8 0 1 1 16 0M12 17l4-5M12 4v2",
  "monitor": "M3 5h18v11H3zM8 20h8M12 16v4",
  // The channels of Notifications: email, Google Chat (a speech bubble), WhatsApp (a bubble with a handset).
  "mail": "M3 6h18v12H3zM3 7l9 6.5L21 7",
  "chat": "M4 4h16v12H9l-5 4zM8 9h8M8 12h5",
  "whatsapp": "M12 3a9 9 0 0 0-7.7 13.6L3 21l4.5-1.2A9 9 0 1 0 12 3ZM9 8.5c0 3.5 3 6.5 6.5 6.5l1-1.5-2-1-1 .8c-1-.5-2-1.5-2.5-2.5l.8-1-1-2L9 8.5Z",
};

/** `label` makes it a picture with a name; without it the icon is decoration. */
export function Icon({ name, className, label }: { name: string; className?: string; label?: string }) {
  return (
    <svg
      className={className ? `ico ${className}` : "ico"} viewBox="0 0 24 24"
      aria-hidden={label ? undefined : true} role={label ? "img" : undefined} aria-label={label}
    >
      <path d={PATHS[name] ?? PATHS.circle} />
    </svg>
  );
}
