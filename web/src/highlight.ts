// Colour for the two languages the app shows: the pipeline file (YAML) and its step commands (shell). A small tokenizer for
// reading, not a parser: the server's parser is the truth about what a file means. Pure, so that node tests it.
// The one promise: the tokens of a line, joined, are the line. The editor draws them under its text box.

/** `""` plain, `c` comment, `k` keyword, `s` string, `n` number, `key` YAML key, `cmd` command, `v` variable, `p` punctuation. */
export type Cls = "" | "c" | "k" | "s" | "n" | "key" | "cmd" | "v" | "p";
export type Tok = [Cls, string];

function lines(tokens: Tok[]): Tok[][] {
  const out: Tok[][] = [[]];
  for (const [cls, text] of tokens) {
    text.split("\n").forEach((part, i) => {
      if (i) out.push([]);
      if (part) out[out.length - 1]!.push([cls, part]);
    });
  }
  return out;
}

const KEYWORDS = new Set(["if", "then", "elif", "else", "fi", "for", "while", "until", "do", "done", "case", "esac", "in", "function"]);
const NOT_BEFORE_A_COMMAND = new Set(["for", "in", "case", "function", "fi", "done", "esac"]);

export function shell(text: string): Tok[][] {
  const out: Tok[] = [];
  let i = 0;
  let quoted = false; // inside "..."
  let command = true; // the next word is a command
  let heredocs: string[] = [];
  const push = (cls: Cls, to: number) => {
    if (to > i) out.push([cls, text.slice(i, to)]);
    i = to;
  };
  const match = (re: RegExp) => { re.lastIndex = i; return re.exec(text); };
  while (i < text.length) {
    const c = text[i]!;
    if (c === "$") {
      const v = match(/\$(\{[^}\n]*\}?|[A-Za-z_]\w*|[0-9@*#?$!-])/y);
      if (v) { push("v", i + v[0].length); command = false; }
      else if (text[i + 1] === "(") { push("p", i + 2); command = true; }
      else push(quoted ? "s" : "", i + 1);
      continue;
    }
    if (quoted) {
      if (c === '"') { push("s", i + 1); quoted = false; }
      else push("s", i + (c === "\\" ? 2 : match(/[^"\\$]+/y)![0].length));
      continue;
    }
    if (c === "\n") {
      push("", i + 1);
      command = true;
      // The bodies of the here-documents that the line opened: text, up to each end word.
      for (const end of heredocs) {
        while (i < text.length) {
          const next = text.indexOf("\n", i);
          const stop = next < 0 ? text.length : next;
          const last = text.slice(i, stop).trim() === end;
          push(last ? "k" : "s", stop);
          if (i < text.length) push("", i + 1);
          if (last) break;
        }
      }
      heredocs = [];
      continue;
    }
    if (c === "#" && (i === 0 || /[\s;&|(]/.test(text[i - 1]!))) { const end = text.indexOf("\n", i); push("c", end < 0 ? text.length : end); continue; }
    if (c === "'") { const end = text.indexOf("'", i + 1); push("s", end < 0 ? text.length : end + 1); command = false; continue; }
    if (c === '"') { push("s", i + 1); quoted = true; command = false; continue; }
    if (c === "\\") { push("", i + 2 > text.length ? text.length : i + 2); continue; }
    const here = match(/<<-?[ \t]*(["']?)\\?([A-Za-z_][\w-]*)\1/y);
    if (here && text[i + 2] !== "<" && text[i - 1] !== "<") { heredocs.push(here[2]!); push("p", i + here[0].length); continue; }
    if (/[;&|()<>`]/.test(c)) { push("p", i + 1); if (/[;&|(`]/.test(c)) command = true; continue; }
    if (/\s/.test(c)) { push("", i + 1); continue; }
    const word = match(/[^\s;&|()<>'"\\$`]+/y)![0];
    const assign = command ? /^([A-Za-z_]\w*)(\+?=)/.exec(word) : null;
    if (assign) {
      push("v", i + assign[1]!.length);
      push("p", i + assign[2]!.length);
      push("", i + word.length - assign[0].length);
    } else if (word === "{" || word === "}" || word === "!") {
      push("p", i + word.length);
      command = true;
    } else if (KEYWORDS.has(word) && (command || word === "in" || word === "do")) {
      push("k", i + word.length);
      command = !NOT_BEFORE_A_COMMAND.has(word);
    } else if (command) {
      push("cmd", i + word.length);
      command = false;
    } else {
      push(/^-?\d+(\.\d+)?$/.test(word) ? "n" : "", i + word.length);
    }
  }
  return lines(out);
}

const indentOf = (line: string) => line.length - line.trimStart().length;

/** One line of YAML that is not inside a block scalar. `block` says that one starts below. */
function yamlLine(line: string): { toks: Tok[]; block?: { key: string; column: number } } {
  const toks: Tok[] = [];
  let rest = line;
  const take = (cls: Cls, length: number) => {
    if (length > 0) toks.push([cls, rest.slice(0, length)]);
    rest = rest.slice(length);
  };
  const space = () => take("", indentOf(rest));
  space();
  while (/^-(?=\s|$)/.test(rest)) { take("p", 1); space(); }
  const column = line.length - rest.length;
  let key = "";
  const named = /^([A-Za-z_][\w.-]*|"(?:[^"\\]|\\.)*"|'(?:[^']|'')*')(\s*):(?=\s|$)/.exec(rest);
  if (named) {
    key = named[1]!;
    take("key", key.length);
    take("", named[2]!.length);
    take("p", 1);
    space();
  }
  const header = /^[|>][-+0-9]*(?=\s*(#.*)?$)/.exec(rest);
  if (header) {
    take("p", header[0].length);
    space();
    take("c", rest.length);
    return { toks, block: { key, column } };
  }
  const string = /^("(?:[^"\\]|\\.)*"|'(?:[^']|'')*')/.exec(rest);
  if (string) {
    take("s", string[0].length);
    space();
    take(rest.startsWith("#") ? "c" : "", rest.length);
  } else if (/^[[{]/.test(rest)) {
    for (let part; (part = /^("(?:[^"\\]|\\.)*"|'(?:[^']|'')*'|[[\]{},:]|\s+#.*|\s+|[^[\]{},:"'\s]+)/.exec(rest)); ) {
      const word = part[0];
      const cls: Cls = /^\s+#/.test(word) ? "c" : /^["']/.test(word) ? "s" : /^[[\]{},:]$/.test(word) ? "p" : /^\s/.test(word) ? ""
        : /^\s*:/.test(rest.slice(word.length)) ? "key" : /^(-?\d+(\.\d+)?|true|false|null)$/.test(word) ? "n" : "s";
      take(cls, word.length);
    }
    take("", rest.length);
  } else {
    const comment = /(^|\s+)#.*$/.exec(rest);
    const value = comment ? rest.slice(0, comment.index) : rest;
    if (key === "run" && value) {
      toks.push(...(shell(value)[0] ?? []));
      rest = rest.slice(value.length);
    } else {
      take(/^(-?\d+(\.\d+)?|true|false|null|~)$/.test(value) ? "n" : "s", value.length);
    }
    space();
    take("c", rest.length);
  }
  return { toks };
}

export function yaml(text: string): Tok[][] {
  const source = text.split("\n");
  const out: Tok[][] = [];
  for (let i = 0; i < source.length; ) {
    const { toks, block } = yamlLine(source[i++]!);
    out.push(toks);
    if (!block) continue;
    const body: string[] = [];
    while (i < source.length && (!source[i]!.trim() || indentOf(source[i]!) > block.column)) body.push(source[i++]!);
    if (block.key !== "run") { for (const line of body) out.push(line ? [["s", line]] : []); continue; }
    // The commands, without the indent the file needs, so that a quote that runs over lines is seen as one.
    const pad = Math.min(...body.filter((l) => l.trim()).map(indentOf), Infinity);
    const inner = shell(body.map((l) => l.slice(pad)).join("\n"));
    body.forEach((line, k) => {
      const indent = line.slice(0, pad);
      out.push(indent ? [["", indent], ...(inner[k] ?? [])] : (inner[k] ?? []));
    });
  }
  return out;
}

/** The YAML comments (`c`, each from its `#`) or keys (`key`) of some lines of the file, not those inside the commands. */
export function yamlParts(source: string[], want: "c" | "key"): string[] {
  const found: string[] = [];
  for (let i = 0; i < source.length; ) {
    const { toks, block } = yamlLine(source[i++]!);
    for (const [cls, text] of toks) if (cls === want) found.push(text.trim());
    if (block) while (i < source.length && (!source[i]!.trim() || indentOf(source[i]!) > block.column)) i++;
  }
  return found;
}
