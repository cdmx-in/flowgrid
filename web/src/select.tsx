// The one dropdown of the app. A button that shows the label and the choice, and a listbox that opens under it
// (a sheet at the foot of the screen on a small or touch screen). Single or multiple choice, a search box for long
// lists, groups, descriptions, counts, dots, avatars, disabled options with a reason. Nothing else may use <select>:
// test/standards.test.mjs fails when anything does.
import { type KeyboardEvent, type ReactNode, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";

export interface Option {
  value: string;
  label: string;
  /** A muted second line. */
  description?: string;
  icon?: ReactNode;
  /** A coloured dot before the label: a state. */
  dot?: "ok" | "bad" | "warn" | "muted" | "violet" | (string & {});
  /** Before the label: an avatar. */
  avatar?: ReactNode;
  /** How many things have this value, at the end of the row. */
  count?: number;
  /** A heading above this option and the ones after it that share it. */
  group?: string;
  /** The reason it cannot be chosen (a tooltip), or true. */
  disabled?: string | boolean;
}

interface Common {
  options: Option[];
  /** In front of the value, and the name of the control: "Role: Admin". */
  label?: string;
  placeholder?: string;
  /** Makes a hidden input (one for each value of a multiple choice), so that a plain form works. */
  name?: string;
  id?: string;
  "aria-label"?: string;
  /** A search box in the list. Default: when there are more than 8 options. */
  searchable?: boolean;
  /** A button to clear the choice. */
  clearable?: boolean;
  size?: "sm" | "md" | "lg";
  /** The whole width of its container. */
  block?: boolean;
  invalid?: string | boolean;
  disabled?: boolean;
  /** `filter`: a flat pill that turns accent when something is chosen, for a toolbar; it adds a first choice, "All".
   *  `chip`: the same look, for a list that has its own first choice (the one whose value is ""). */
  variant?: "field" | "filter" | "chip";
  /** A toolbar pill that stays neutral when it has a value, such as the page size (it is not a filter). */
  plain?: boolean;
  /** In a filter, the word for "nothing chosen". */
  allLabel?: string;
  emptyText?: string;
}
type Single = Common & { multiple?: false; value?: string; defaultValue?: string; onChange?: (value: string) => void };
type Multi = Common & { multiple: true; value?: string[]; defaultValue?: string[]; onChange?: (value: string[]) => void };
export type SelectProps = Single | Multi;

const arr = (v: string | string[] | undefined) => (Array.isArray(v) ? v : v ? [v] : []);
const blocked = (o: Option) => !!o.disabled;

export function Select(props: SelectProps) {
  const { label, placeholder = "Choose", name, size = "md", block, invalid, disabled, variant = "field", allLabel = "All", emptyText = "Nothing matches", multiple } = props;
  const uid = useId();
  const id = props.id ?? `${uid}-select`;
  const [inner, setInner] = useState<string[]>(arr(props.defaultValue));
  const current = props.value !== undefined ? arr(props.value) : inner;
  // A filter has a first choice, "All", that is the same as nothing chosen.
  const options = useMemo(() => (variant === "filter" && !multiple ? [{ value: "", label: allLabel }, ...props.options] : props.options), [props.options, variant, multiple, allLabel]);
  const searchable = props.searchable ?? options.length > 8;

  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const trigger = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const typed = useRef({ text: "", at: 0 });

  const shown = useMemo(() => {
    const q = query.trim().toLocaleLowerCase();
    return q ? options.filter((o) => `${o.label} ${o.description ?? ""}`.toLocaleLowerCase().includes(q)) : options;
  }, [options, query]);
  const selected = options.filter((o) => current.includes(o.value) && (o.value !== "" || !multiple));
  const real = selected.filter((o) => o.value !== "");

  const commit = (next: string[]) => {
    if (props.value === undefined) setInner(next);
    if (props.multiple) props.onChange?.(next); else (props as Single).onChange?.(next[0] ?? "");
  };
  const close = (refocus: boolean) => { setOpen(false); setQuery(""); if (refocus) trigger.current?.focus(); };
  const choose = (o: Option) => {
    if (blocked(o)) return;
    if (multiple) commit(current.includes(o.value) ? current.filter((v) => v !== o.value) : [...current, o.value]);
    else { commit(o.value ? [o.value] : []); close(true); }
  };
  const step = (from: number, dir: 1 | -1) => {
    for (let i = from + dir; i >= 0 && i < shown.length; i += dir) if (!blocked(shown[i]!)) return i;
    return from;
  };

  // Open: start on the choice, put the list where it fits, keep it there, and close on a click outside.
  useEffect(() => {
    if (!open) return;
    const at = shown.findIndex((o) => current.includes(o.value) && !blocked(o));
    setActive(at >= 0 ? at : shown.findIndex((o) => !blocked(o)));
    (search.current ?? list.current)?.focus({ preventScroll: true });
    const away = (e: PointerEvent) => {
      const t = e.target as Node;
      if (!pop.current?.contains(t) && !trigger.current?.parentElement?.contains(t)) close(false);
    };
    addEventListener("pointerdown", away);
    return () => removeEventListener("pointerdown", away);
  }, [open]);
  useLayoutEffect(() => {
    if (!open) return;
    const place = () => {
      const t = trigger.current, p = pop.current;
      if (!t || !p) return;
      const r = t.getBoundingClientRect(), vh = innerHeight, vw = innerWidth;
      const width = Math.min(Math.max(r.width, 224), vw - 16);
      const below = vh - r.bottom - 8, above = r.top - 8;
      const up = below < 240 && above > below;
      p.classList.toggle("up", up);
      p.style.setProperty("--pop-left", `${Math.max(8, Math.min(r.left, vw - width - 8))}px`);
      p.style.setProperty("--pop-top", `${r.bottom + 4}px`);
      p.style.setProperty("--pop-bottom", `${vh - r.top + 4}px`);
      p.style.setProperty("--pop-width", `${width}px`);
      p.style.setProperty("--pop-max", `${Math.max(160, Math.min(480, up ? above : below))}px`);
    };
    place();
    addEventListener("resize", place);
    addEventListener("scroll", place, true);
    return () => { removeEventListener("resize", place); removeEventListener("scroll", place, true); };
  }, [open, shown.length]);
  useEffect(() => { if (open) document.getElementById(`${id}-o${active}`)?.scrollIntoView({ block: "nearest" }); }, [active, open]);
  useEffect(() => { if (open) setActive(shown.findIndex((o) => !blocked(o))); }, [query]);

  const keys = (e: KeyboardEvent) => {
    const k = e.key;
    // In the search box, Home and End move the caret, as in any text field.
    if (e.target === search.current && (k === "Home" || k === "End")) return;
    if (k === "ArrowDown") setActive(step(active, 1));
    else if (k === "ArrowUp") setActive(step(active, -1));
    else if (k === "Home") setActive(step(-1, 1));
    else if (k === "End") setActive(step(shown.length, -1));
    else if (k === "Enter" || (k === " " && e.target !== search.current)) { const o = shown[active]; if (o) choose(o); }
    else if (k === "Escape") close(true);
    else if (k === "Tab") { close(true); return; }
    else if (!searchable && k.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey) {
      // Type-ahead: the first option that starts with what was typed in the last moment.
      const now = Date.now();
      typed.current = { text: (now - typed.current.at > 700 ? "" : typed.current.text) + k.toLocaleLowerCase(), at: now };
      const at = shown.findIndex((o) => !blocked(o) && o.label.toLocaleLowerCase().startsWith(typed.current.text));
      if (at >= 0) setActive(at);
    } else return;
    e.preventDefault();
    e.stopPropagation();
  };
  const onTrigger = (e: KeyboardEvent) => {
    if (["ArrowDown", "ArrowUp", "Enter", " "].includes(e.key)) { e.preventDefault(); setOpen(true); }
  };

  // An option whose value is "" is a choice too ("All projects", "Off"): show its name, not the placeholder.
  const blank = options.find((o) => o.value === "")?.label;
  const none = blank ?? (variant === "field" ? placeholder : allLabel);
  const text = multiple ? (real.length === 0 ? none : real.length === 1 ? real[0]!.label : `${real.length} selected`)
    : (real[0]?.label ?? none);
  const empty = real.length === 0;
  const toolbar = variant !== "field";
  const host = typeof document !== "undefined" ? (trigger.current?.closest("dialog") ?? document.body) : null;
  const groups: { name: string; items: { o: Option; i: number }[] }[] = [];
  shown.forEach((o, i) => {
    const name = o.group ?? "";
    const last = groups[groups.length - 1];
    if (last && last.name === name) last.items.push({ o, i }); else groups.push({ name, items: [{ o, i }] });
  });

  return (
    <span className={`select ${variant} ${size}${block ? " block" : ""}${open ? " open" : ""}`} data-active={toolbar && !empty && !props.plain ? "" : undefined}>
      <button ref={trigger} id={id} type="button" className={`select-trigger${invalid ? " invalid" : ""}`} disabled={disabled} aria-haspopup="listbox" aria-expanded={open}
        aria-controls={open ? `${id}-list` : undefined} aria-label={props["aria-label"]} aria-invalid={invalid ? true : undefined} onClick={() => (open ? close(false) : setOpen(true))} onKeyDown={onTrigger}>
        {/* In a toolbar a filter that is not set is only its name: "Category". Screen readers still hear its value. */}
        {label && <span className="select-label">{label}{toolbar && empty ? "" : ": "}</span>}
        {!multiple && real[0]?.dot && <span className={`select-dot ${real[0].dot}`} aria-hidden="true" />}
        {!multiple && real[0]?.icon}
        <span className={`select-value${empty && variant === "field" && !blank ? " placeholder" : ""}${toolbar && empty ? " sr" : ""}`}>{text}</span>
        <svg className="select-chevron" viewBox="0 0 24 24" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
      </button>
      {props.clearable && !empty && !disabled && (
        <button type="button" className="select-clear" aria-label={`Clear ${label ?? "choice"}`} onClick={() => { commit([]); trigger.current?.focus(); }}>
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18" /></svg>
        </button>
      )}
      {name && (multiple ? current.map((v) => <input key={v} type="hidden" name={name} value={v} />) : <input type="hidden" name={name} value={current[0] ?? ""} />)}
      {typeof invalid === "string" && invalid && <small className="bad select-error">{invalid}</small>}
      {open && host && createPortal(
        <>
          <div className="select-scrim" onClick={() => close(false)} />
          <div ref={pop} className="select-pop" onKeyDown={keys}>
            <div className="select-sheet-title" aria-hidden="true">{label ?? placeholder}</div>
            {searchable && (
              <input ref={search} type="search" className="select-search" role="combobox" aria-expanded="true" aria-controls={`${id}-list`} aria-activedescendant={shown[active] ? `${id}-o${active}` : undefined}
                aria-label={`Search ${label ?? "options"}`} placeholder="Search" value={query} autoComplete="off" onChange={(e) => setQuery(e.target.value)} />
            )}
            <div ref={list} id={`${id}-list`} role="listbox" tabIndex={-1} className="select-list" aria-multiselectable={multiple || undefined} aria-label={label ?? placeholder}
              aria-activedescendant={shown[active] ? `${id}-o${active}` : undefined}>
              {groups.map((g) => (
                <div key={g.name} role={g.name ? "group" : "presentation"} aria-label={g.name || undefined}>
                  {g.name && <div className="select-group" aria-hidden="true">{g.name}</div>}
                  {g.items.map(({ o, i }) => {
                    const on = current.includes(o.value) && (o.value !== "" || !multiple);
                    const isAll = variant === "filter" && !multiple && o.value === "" && empty;
                    return (
                      <div key={o.value} id={`${id}-o${i}`} role="option" aria-selected={on || isAll} aria-disabled={blocked(o) || undefined} title={typeof o.disabled === "string" ? o.disabled : undefined}
                        className={`select-opt${i === active ? " active" : ""}${on || isAll ? " on" : ""}`} onMouseMove={() => { if (!blocked(o) && i !== active) setActive(i); }} onClick={() => choose(o)}>
                        {multiple ? <span className="select-box" aria-hidden="true" /> : null}
                        {o.avatar}{o.dot && <span className={`select-dot ${o.dot}`} aria-hidden="true" />}{o.icon}
                        <span className="select-text"><span className="select-name">{o.label}</span>{o.description && <small className="muted">{o.description}</small>}</span>
                        {o.count !== undefined && <span className="select-count">{o.count}</span>}
                        {!multiple && (on || isAll) && <svg className="select-check" viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12 5 5 9-10" /></svg>}
                      </div>
                    );
                  })}
                </div>
              ))}
              {shown.length === 0 && <p className="select-empty muted">{emptyText}</p>}
            </div>
            {multiple && (
              <div className="select-foot">
                <button type="button" className="ghost" disabled={empty} onClick={() => commit([])}>Clear</button>
                <button type="button" className="primary" onClick={() => close(true)}>Done</button>
              </div>
            )}
          </div>
        </>,
        host,
      )}
    </span>
  );
}

/** A filter in a toolbar: "Role: All", and the choice when there is one. */
export function FilterSelect(props: SelectProps) {
  return <Select {...props} variant="filter" />;
}
