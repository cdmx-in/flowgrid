// A list of sessions, for your own (account.tsx) and, for an admin, anyone's (users.tsx): the device and its
// user agent, the address, how and when it was signed in, and a way to end each one, asked first.
import { type ReactNode, useState } from "react";
import { type SessionInfo } from "./api";
import { ConfirmDialog } from "./dialog";
import { parseAgent } from "./format";
import { Time } from "./timeview";
import { Where } from "./ui";
import "./userpage.css";

// Stroke glyphs for the browser of `parseAgent`'s names; anything else is a globe, a tool a prompt.
const GLOBE = "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM3 12h18M12 3c2.5 2.5 3.8 5.5 3.8 9S14.500 18.500 12 21c-2.500-2.500-3.800-5.500-3.800-9S9.500 5.500 12 3Z";
const PROMPT = "M3 4h18v16H3zM7 9l3 3-3 3M13 15h4";
const BROWSERS: Record<string, string> = {
  Chrome: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM12 8.500a3.500 3.500 0 1 0 0 7 3.500 3.500 0 0 0 0-7ZM12 8.500h8M9 13.700 4.800 6.800M15 13.800 11 20.900",
  Firefox: "M12 3a9 9 0 1 0 9 9c0-2-1-4-2.500-5 .5 2-1 3-2 3-1.500 0-1.500-2.500-4.500-2.500-2.500 0-4.500 2-4.500 4.500S10 16 12.500 16c2 0 3.500-1.500 3.500-3",
  Safari: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM15.500 8.500l-2 5-5 2 2-5z",
  Edge: "M3.500 15c0-6 4-10 9-10 4.500 0 8 3 8 7 0 2-1.500 3.500-4 3.500-3 0-3-2-2.500-3M3.500 15c1.500 4 5 6 9 6 2 0 4-.700 5.500-2M3.500 15c.500-3 3-5 6-5",
  Opera: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM12 7c-2 0-3 2.200-3 5s1 5 3 5 3-2.200 3-5-1-5-3-5Z",
  curl: PROMPT, Wget: PROMPT, HTTPie: PROMPT,
};
// And the system, as a small mark on the corner of the browser's.
const SYSTEMS: Record<string, string> = {
  Windows: "M4 5.500 11 4.500V11H4ZM13 4.200 20 3v8h-7ZM4 13h7v6.500l-7-1ZM13 13h7v8l-7-1.200Z",
  macOS: "M16 4c-1.500 .2-3 1.400-3 3 1.600 0 3-1.400 3-3ZM12 8.500c-1 0-2-1-3.500-1C6 7.500 4 9.800 4 13c0 3.700 2.800 8 4.700 8 1.200 0 1.800-.800 3.300-.800s2 .8 3.300 .8c1.700 0 3.400-3 4-5-2-.8-2.800-2.500-2.800-4 0-1.600 .9-2.900 2.100-3.600C17.700 7.700 16.500 7.500 15.500 7.500c-1.500 0-2.500 1-3.500 1Z",
  Linux: "M4 6l6 6-6 6M12 18h8",
  Android: "M5 18v-5a7 7 0 0 1 14 0v5ZM8 7 6.500 4.500M16 7l1.500-2.500M9 13h.01M15 13h.01",
  iOS: "M7 3h10v18H7zM11 18h2",
  ChromeOS: "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6ZM12 9h8",
};

const Glyph = ({ d, className }: { d: string; className: string }) => <svg className={className} viewBox="0 0 24 24" aria-hidden="true"><path d={d} /></svg>;

/** "Chrome 148 on Windows", the same words everywhere. */
export function deviceName(ua: string): string {
  const { browser, os } = parseAgent(ua);
  return os ? `${browser} on ${os}` : browser;
}

function Device({ row }: { row: SessionInfo }) {
  const { browser, os } = parseAgent(row.user_agent);
  const system = SYSTEMS[os.replace(/ .*/, "")];
  const name = deviceName(row.user_agent);
  return (
    <div className="sess-device">
      <span className="sess-tile" aria-hidden="true">
        <Glyph className="sess-browser" d={BROWSERS[browser.replace(/ \d+$/, "")] ?? GLOBE} />
        {system && <Glyph className="sess-system" d={system} />}
      </span>
      <div className="sess-what">
        <p className="sess-name"><strong>{name}</strong>{row.current && <span className="badge">This device</span>}</p>
        {/* Only when the words above do not say what it is. <bdi> keeps its direction to itself. */}
        {name.startsWith("Unknown") && <p className="sess-agent muted">{row.user_agent ? <bdi>{row.user_agent}</bdi> : "No user agent sent"}</p>}
      </div>
    </div>
  );
}

/**
 * The sessions, one to a row; on a narrow page each is a card. `verb` is what ending one is called: "Revoke"
 * for an admin, "Sign out" on your own account. `question` says what ending this one will do.
 */
export function SessionList({ rows, verb, busy, question, onEnd }: {
  rows: SessionInfo[]; verb: "Revoke" | "Sign out"; busy: boolean; question: (row: SessionInfo) => ReactNode; onEnd: (row: SessionInfo) => Promise<void>;
}) {
  const [asked, setAsked] = useState<SessionInfo | null>(null);
  return (
    <div className="sess-box">
      <table className="sess">
        <caption className="sr">Open sessions, this device first, then the most recently used</caption>
        <thead>
          <tr>
            <th scope="col" className="sess-c-device">Device</th><th scope="col">IP address</th><th scope="col">Signed in with</th>
            <th scope="col">Signed in</th><th scope="col">Last seen</th><th scope="col">Expires</th><th scope="col" className="sess-c-end"><span className="sr">{verb}</span></th>
          </tr>
        </thead>
        <tbody>
          {rows.map((r) => (
            <tr key={r.id}>
              <td className="sess-c-device"><Device row={r} /></td>
              <td data-label="IP address">{r.address ? <><code>{r.address}</code><Where at={r.location} /></> : <span className="muted">Unknown</span>}</td>
              <td data-label="Signed in with">{r.provider ?? "Password"}</td>
              <td data-label="Signed in"><Time at={r.created_at} relative /></td>
              <td data-label="Last seen"><Time at={r.last_seen_at} relative /></td>
              <td data-label="Expires"><Time at={r.expires_at} relative /></td>
              <td className="sess-c-end">
                <button type="button" className="danger" disabled={busy} aria-label={`${verb} ${r.current ? "this device" : `${deviceName(r.user_agent)}, ${r.address || "unknown address"}`}`} onClick={() => setAsked(r)}>{verb}</button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <ConfirmDialog open={!!asked} onClose={() => setAsked(null)} title={`${verb} ${asked?.current ? "this device" : "session"}`} tone="danger" confirm={verb} busy={busy}
        onConfirm={async () => { await onEnd(asked!); setAsked(null); }}>
        {asked && (
          <>
            <p><strong>{deviceName(asked.user_agent)}</strong>{asked.address ? <> at <code>{asked.address}</code></> : null}, last seen <Time at={asked.last_seen_at} relative />.</p>
            <p>{question(asked)}</p>
          </>
        )}
      </ConfirmDialog>
    </div>
  );
}
