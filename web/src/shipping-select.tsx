// The two controls of log shipping that a browser would draw by itself: the shared Select, with its
// hint under it, and the shared Dialog, with a box to tick first when the question needs one.
import { type ReactNode, useState } from "react";
import { Dialog } from "./dialog";
import { Select } from "./select";

export interface Choice<T extends string> { value: T; label: string; description?: string }

export function ShipSelect<T extends string>({ label, value, onChange, options, hint }: {
  label: string; value: T; onChange: (value: T) => void; options: Choice<T>[]; hint?: ReactNode;
}) {
  const current = options.find((o) => o.value === value);
  return (
    <label className="ship-select">
      {label}
      <Select value={value} onChange={(v) => onChange(v as T)} options={options} block />
      {(current?.description || hint) && <small>{current?.description} {hint}</small>}
    </label>
  );
}

/** Asks before something that cannot be taken back. Escape and Cancel close it. */
export function ShipConfirm({ title, children, confirm, danger, busy, check, onConfirm, onCancel }: {
  title: string; children: ReactNode; confirm: string; danger?: boolean; busy?: boolean;
  /** A box that must be ticked first, with this text. */
  check?: string; onConfirm: () => void; onCancel: () => void;
}) {
  const [ticked, setTicked] = useState(false);
  return (
    <Dialog open onClose={onCancel} title={title} size="sm" busy={busy}
      footer={<>
        <button type="button" disabled={busy} onClick={onCancel}>Cancel</button>
        <button type="button" className={danger ? "danger solid" : "primary"} disabled={busy || (!!check && !ticked)} onClick={onConfirm}>{confirm}</button>
      </>}>
      <div className="stack">
        {children}
        {check && <label className="check"><input type="checkbox" checked={ticked} onChange={(e) => setTicked(e.target.checked)} />{check}</label>}
      </div>
    </Dialog>
  );
}
