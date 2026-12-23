// Tabs: a tablist with arrow keys, Home and End, one tab in the tab order at a time, and the ids that tie a tab to its panel.
// The chosen tab lives where the owner keeps it (the address, with useQueryState); the panel is drawn by the owner:
// <div role="tabpanel" id={panelId(prefix, tab)} aria-labelledby={tabId(prefix, tab)}>.
// A tab may carry an icon and a count (a number of sessions, of projects). The look is in entity.css, shared with the
// link tabs of a project (activity.tsx, `TabLabel`).
import { type KeyboardEvent, useRef } from "react";
import { Icon } from "./icons";

export const tabId = (prefix: string, tab: string) => `${prefix}-tab-${tab}`;
export const panelId = (prefix: string, tab: string) => `${prefix}-panel-${tab}`;

export interface TabItem { id: string; label: string; icon?: string; count?: number | string }

/** The inside of a tab, whether it is a button here or a link in a project's tabs: icon, word, count. */
export const TabLabel = ({ tab }: { tab: Omit<TabItem, "id"> }) => (
  <>
    {tab.icon && <Icon name={tab.icon} />}
    <span className="tab-text">{tab.label}{tab.count !== undefined && <span className="tab-count">{tab.count}</span>}</span>
  </>
);

export function Tabs({ prefix, label, tabs, value, onChange }: {
  prefix: string; label: string; tabs: TabItem[]; value: string; onChange: (id: string) => void;
}) {
  const list = useRef<HTMLDivElement>(null);
  const keys = (e: KeyboardEvent) => {
    const at = tabs.findIndex((t) => t.id === value);
    const to = e.key === "ArrowRight" ? (at + 1) % tabs.length : e.key === "ArrowLeft" ? (at - 1 + tabs.length) % tabs.length : e.key === "Home" ? 0 : e.key === "End" ? tabs.length - 1 : -1;
    if (to < 0) return;
    e.preventDefault();
    onChange(tabs[to]!.id);
    list.current?.querySelectorAll<HTMLElement>('[role="tab"]')[to]?.focus();
  };
  return (
    <div ref={list} role="tablist" aria-label={label} className="tabs-inline" onKeyDown={keys}>
      {tabs.map((t) => (
        <button key={t.id} type="button" role="tab" id={tabId(prefix, t.id)} aria-controls={panelId(prefix, t.id)} aria-selected={value === t.id} tabIndex={value === t.id ? 0 : -1}
          onClick={() => onChange(t.id)}><TabLabel tab={t} /></button>
      ))}
    </div>
  );
}
