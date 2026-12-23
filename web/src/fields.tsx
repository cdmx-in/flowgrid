// Form controls that are not a dropdown: they are styled in style.css so that nothing looks like a browser default.
import { useId } from "react";
import { Select } from "./select";

const HOURS = Array.from({ length: 12 }, (_, i) => ({ value: String(i + 1), label: String(i + 1) }));
const MINUTES = Array.from({ length: 60 }, (_, i) => ({ value: String(i), label: String(i).padStart(2, "0") }));
const AMPM = [{ value: "AM", label: "AM" }, { value: "PM", label: "PM" }];
const two = (n: number) => String(n).padStart(2, "0");

/** "2026-12-22T22:29" as the three things a person reads: the date, the hour on a 12-hour clock, the minute, and AM or PM. */
export function splitValue(value: string): { date: string; hour: number; minute: number; ampm: "AM" | "PM" } {
  const m = /^(\d{4}-\d{2}-\d{2})T(\d{2}):(\d{2})/.exec(value);
  const h = m ? Number(m[2]) : 0;
  return { date: m?.[1] ?? "", hour: h % 12 || 12, minute: m ? Number(m[3]) : 0, ampm: h < 12 ? "AM" : "PM" };
}

/** The other way round. An empty date is an empty value. */
export function joinValue(f: { date: string; hour: number; minute: number; ampm: "AM" | "PM" }): string {
  if (!f.date) return "";
  return `${f.date}T${two((f.hour % 12) + (f.ampm === "PM" ? 12 : 0))}:${two(f.minute)}`;
}

/**
 * A date and a time, on a 12-hour clock with AM and PM whatever the browser's language: the date is the browser's date
 * control, the time is three of the shared dropdowns. `value` is "2026-12-22T22:29" (24-hour, in the reader's zone), or "".
 */
export function DateTimeInput({ label, value, onChange, min, max }: { label: string; value: string; onChange: (v: string) => void; min?: string; max?: string }) {
  const id = useId();
  const f = splitValue(value);
  const set = (patch: Partial<typeof f>) => onChange(joinValue({ ...f, ...patch }));
  return (
    <fieldset className="field datetime">
      <legend id={id}>{label}</legend>
      <input type="date" aria-labelledby={id} value={f.date} min={min?.slice(0, 10)} max={max?.slice(0, 10)} onChange={(e) => set({ date: e.target.value })} />
      <Select aria-label={`${label}, hour`} size="sm" options={HOURS} value={String(f.hour)} onChange={(v) => set({ hour: Number(v) })} />
      <span aria-hidden="true">:</span>
      <Select aria-label={`${label}, minute`} size="sm" options={MINUTES} value={String(f.minute)} onChange={(v) => set({ minute: Number(v) })} />
      <Select aria-label={`${label}, AM or PM`} size="sm" options={AMPM} value={f.ampm} onChange={(v) => set({ ampm: v === "PM" ? "PM" : "AM" })} />
    </fieldset>
  );
}
