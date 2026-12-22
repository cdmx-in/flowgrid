// A log as blocks of bounded size, so that appending re-renders only the last one and the
// browser can skip laying out the ones off screen.

export interface Block { text: string; start: number; lines: number }

const LINES = 200;
const CHARS = 16_000;
// Colour and cursor codes of terminal programs. They are removed, not interpreted.
const ANSI = /\x1b\[[0-?]*[ -/]*[@-~]/g;

export function append(blocks: Block[], text: string): Block[] {
  if (!text) return blocks;
  const out = blocks.slice();
  const last = out.pop() ?? { text: "", start: 1, lines: 0 };
  let rest = (last.text + text).replace(ANSI, "");
  let start = last.start;
  while (rest) {
    let end = 0;
    let lines = 0;
    while (lines < LINES) {
      const next = rest.indexOf("\n", end);
      if (next < 0 || next >= CHARS) break;
      end = next + 1;
      lines++;
    }
    // Full: by lines, or by size. A line longer than a block is cut.
    let cut = end;
    if (lines < LINES) cut = rest.length <= CHARS ? rest.length : end || CHARS;
    out.push({ text: rest.slice(0, cut), start, lines });
    start += lines;
    rest = rest.slice(cut);
  }
  return out;
}
