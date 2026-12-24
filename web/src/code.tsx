// Code as the app shows it: a file tab with a copy button, numbered lines with colour, and a foot that says what it is.
// `CodeBlock` is to read. `CodeEditor` is the same with a text box laid over the coloured lines: both wrap alike and the box
// is as tall as the lines, so that the caret, the selection and the scrolling cannot drift. Styles: pipeline.css.
import { type KeyboardEvent, type ReactNode, type RefObject, useEffect, useMemo, useRef, useState } from "react";
import { insertion, lineRange } from "./editor";
import { shell, type Tok, yaml } from "./highlight";
import { Icon } from "./icons";
import { copyText } from "./tokenpages";
import "./pipeline.css";

export type Lang = "yaml" | "shell";
const LANG: Record<Lang, { name: string; icon: string; colour: (text: string) => Tok[][] }> = {
  yaml: { name: "YAML", icon: "file_code", colour: yaml },
  shell: { name: "Shell", icon: "play", colour: shell },
};

/** What is wrong with a line, by its number from 1. */
export type Marks = Map<number, { kind: "error" | "warning"; text: string }>;

function Copy({ text, what }: { text: string; what: string }) {
  const [state, setState] = useState<"" | "done" | "failed">("");
  useEffect(() => {
    if (!state) return;
    const timer = setTimeout(() => setState(""), 2000);
    return () => clearTimeout(timer);
  }, [state]);
  return (
    <>
      <button type="button" className="pl-copy" aria-label={`Copy ${what}`} onClick={async () => setState((await copyText(text)) ? "done" : "failed")}>
        <Icon name={state === "done" ? "check" : state === "failed" ? "x" : "copy"} />{state === "done" ? "Copied" : state === "failed" ? "Failed" : "Copy"}
      </button>
      <span role="status" className="sr">{state === "done" ? `${what} copied` : state === "failed" ? "Could not copy. Select the text and copy it by hand." : ""}</span>
    </>
  );
}

/** `name` is on the tab. `what`, where that does not tell one box from another, is what a screen reader calls it. */
function Frame({ name, what = name, lang, text, hint, children }: { name: string; what?: string; lang: Lang; text: string; hint?: string; children: ReactNode }) {
  const count = text ? text.replace(/\n$/, "").split("\n").length : 0;
  return (
    <figure className="pl-code">
      <div className="pl-strip">
        <span className="pl-tab"><Icon name={LANG[lang].icon} /><span>{name}</span></span>
        <Copy text={text} what={what} />
      </div>
      {children}
      <figcaption className="pl-foot"><span>{LANG[lang].name}</span>{hint && <span className="pl-keys">{hint}</span>}<span>{count} {count === 1 ? "line" : "lines"}</span></figcaption>
    </figure>
  );
}

function Rows({ tokens, marks }: { tokens: Tok[][]; marks?: Marks }) {
  return (
    <>
      {tokens.map((line, i) => {
        const mark = marks?.get(i + 1);
        return (
          <div key={i} className={mark ? `pl-row ${mark.kind}` : "pl-row"} data-line={i + 1} title={mark?.text}>
            <span className="pl-no" aria-hidden="true">{i + 1}</span>
            <code className="pl-line">{line.map(([cls, text], k) => (cls ? <span key={k} className={`pl-t-${cls}`}>{text}</span> : text))}{line.length === 0 && "\u200b"}</code>
            {mark && <span className="sr">{mark.kind}: {mark.text}</span>}
          </div>
        );
      })}
    </>
  );
}

/** Puts the cursor on a line of a CodeEditor, and brings the line into sight. */
export function selectLine(box: HTMLTextAreaElement | null, line: number) {
  if (!box) return;
  box.focus({ preventScroll: true });
  box.setSelectionRange(...lineRange(box.value, line));
  box.parentElement?.querySelector(`[data-line="${line}"]`)?.scrollIntoView({ block: "nearest" });
}

export function CodeBlock({ name, what = name, lang, text, marks }: { name: string; what?: string; lang: Lang; text: string; marks?: Marks }) {
  // A file ends with a newline, which is not a line of its own.
  const tokens = useMemo(() => LANG[lang].colour(text.replace(/\n$/, "")), [lang, text]);
  return (
    <Frame name={name} what={what} lang={lang} text={text}>
      <div className="pl-body" tabIndex={0} role="group" aria-label={what}><Rows tokens={tokens} marks={marks} /></div>
    </Frame>
  );
}

export function CodeEditor({ name, what, lang, label, value, onChange, box, marks, invalid, describedBy, id }: {
  name: string; what?: string; lang: Lang; label: string; value: string; onChange: (value: string) => void;
  box?: RefObject<HTMLTextAreaElement | null>; marks?: Marks; invalid?: boolean; describedBy?: string; id?: string;
}) {
  // Escape hands Tab back to the browser, so that the keyboard is never trapped.
  const free = useRef(false);
  const tokens = useMemo(() => LANG[lang].colour(value), [lang, value]);
  const key = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Escape") { free.current = true; return; }
    if (e.shiftKey || e.ctrlKey || e.metaKey || e.altKey || (e.key === "Tab" && free.current)) return;
    free.current = false;
    const el = e.currentTarget;
    const text = insertion(e.key, el.value, el.selectionStart);
    if (text === null) return;
    e.preventDefault();
    el.setRangeText(text, el.selectionStart, el.selectionEnd, "end");
    onChange(el.value);
  };
  return (
    <Frame name={name} what={what} lang={lang} text={value} hint="Escape, then Tab, leaves the editor">
      <div className="pl-body">
        <div className="pl-edit">
          <div aria-hidden="true"><Rows tokens={tokens} marks={marks} /></div>
          <textarea id={id} ref={box} className="pl-input" aria-label={label} aria-invalid={invalid || undefined} aria-describedby={describedBy}
            spellCheck={false} autoCapitalize="off" autoComplete="off" value={value} onKeyDown={key} onBlur={() => { free.current = false; }} onChange={(e) => onChange(e.target.value)}
            onScroll={(e) => { e.currentTarget.scrollTop = 0; }} />
        </div>
      </div>
    </Frame>
  );
}
