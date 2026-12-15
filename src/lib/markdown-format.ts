// Pure text edits for Markdown formatting: each function takes the text and the
// selection and returns an Edit, so the same code serves any text field and
// is tested without a DOM.
/** A change to a text: replace value[from, to) with `insert`, then select selStart..selEnd of the new text */
export interface Edit {
  from: number;
  to: number;
  insert: string;
  selStart: number;
  selEnd: number;
}

export type InlineMark = "bold" | "italic" | "strike" | "code" | "math";
export type LineKind = "heading" | "bullet" | "number" | "quote";

const MARKS: Record<InlineMark, string> = { bold: "**", italic: "*", strike: "~~", code: "`", math: "$" };

/** The text after an edit */
export function applyEdit(value: string, e: Edit): string {
  return value.slice(0, e.from) + e.insert + value.slice(e.to);
}

/** Wrap the selection in a mark (**, *, ~~, `, $), or take the mark off if it is already there; with no selection, open an empty pair with the cursor inside */
export function toggleInline(value: string, start: number, end: number, mark: InlineMark): Edit {
  const m = MARKS[mark];
  const n = m.length;
  const sel = value.slice(start, end);
  // A single * must not unwrap half of a **
  const single = m === "*";

  const outside =
    start >= n &&
    value.slice(start - n, start) === m &&
    value.slice(end, end + n) === m &&
    (!single || (value[start - n - 1] !== "*" && value[end + n] !== "*"));
  if (outside) {
    return { from: start - n, to: end + n, insert: sel, selStart: start - n, selEnd: end - n };
  }

  const inside =
    sel.length >= 2 * n &&
    sel.startsWith(m) &&
    sel.endsWith(m) &&
    (!single || (sel[1] !== "*" && sel[sel.length - 2] !== "*"));
  if (inside) {
    return { from: start, to: end, insert: sel.slice(n, sel.length - n), selStart: start, selEnd: end - 2 * n };
  }

  return { from: start, to: end, insert: m + sel + m, selStart: start + n, selEnd: end + n };
}

const OWN: Record<Exclude<LineKind, "heading">, RegExp> = {
  bullet: /^[-*+][ \t]+/,
  number: /^\d+[.)][ \t]+/,
  quote: /^>[ \t]?/,
};
const STRIP: Record<LineKind, RegExp> = {
  heading: /^#{1,6}[ \t]+/,
  bullet: /^(?:[-*+]|\d+[.)])[ \t]+/,
  number: /^(?:[-*+]|\d+[.)])[ \t]+/,
  quote: /^>[ \t]?/,
};

function hasKind(line: string, kind: LineKind, level: number): boolean {
  if (kind === "heading") {
    const h = /^(#{1,6})[ \t]+/.exec(line);
    return h !== null && h[1].length === level;
  }
  return OWN[kind].test(line);
}

/** Give the lines the selection touches a heading, list or quote prefix, or take it off if they all have it; a heading replaces another level */
export function toggleLines(value: string, start: number, end: number, kind: LineKind, level = 1): Edit {
  const from = value.lastIndexOf("\n", start - 1) + 1;
  // A selection that ends at the start of a line leaves that line out
  const last = end > start && value[end - 1] === "\n" ? end - 1 : end;
  const found = value.indexOf("\n", last);
  const to = found === -1 ? value.length : found;
  const lines = value.slice(from, to).split("\n");

  const single = lines.length === 1;
  const active = (l: string) => single || l.trim() !== "";
  const targets = lines.filter(active);
  const remove = targets.every((l) => hasKind(l, kind, level));

  let count = 0;
  const out = lines.map((l) => {
    if (!active(l)) return l;
    const bare = l.replace(STRIP[kind], "");
    if (remove) return bare;
    count += 1;
    if (kind === "heading") return "#".repeat(level) + " " + bare;
    if (kind === "bullet") return "- " + bare;
    if (kind === "number") return count + ". " + bare;
    return "> " + bare;
  });
  const insert = out.join("\n");

  if (start === end) {
    const delta = insert.length - (to - from);
    const cursor = Math.max(from, start + delta);
    return { from, to, insert, selStart: cursor, selEnd: cursor };
  }
  return { from, to, insert, selStart: from, selEnd: from + insert.length };
}

/** Turn the selection into [text](https://), with the cursor after https:// to type the rest; with no selection, [](https://) with the cursor in the brackets */
export function insertLink(value: string, start: number, end: number): Edit {
  const sel = value.slice(start, end);
  // The address starts with its scheme, so the link opens once the rest is
  // typed: without one it would be a relative address, which a Markdown
  // cell's link can't open (MarkdownLink.tsx)
  const url = "https://";
  if (sel === "") {
    return { from: start, to: end, insert: `[](${url})`, selStart: start + 1, selEnd: start + 1 };
  }
  const urlEnd = start + sel.length + 3 + url.length;
  return { from: start, to: end, insert: `[${sel}](${url})`, selStart: urlEnd, selEnd: urlEnd };
}

// A list item's marker: indent, then -, * or + or a number with . or ), the
// space after it, and a task box if there is one
const ITEM = /^([ \t]*)([-*+]|(\d{1,9})([.)]))([ \t]+)(\[[ xX]\][ \t]+)?/;
// A thematic break such as - - - or * * *, which starts like a list item
const BREAK = /^[ \t]*([-*_])([ \t]*\1){2,}[ \t]*$/;
// A line that opens or closes a fenced code block
const FENCE = /^[ \t]*(```|~~~)/;

/**
 * Return on a list item: a new item below with the same marker (the next
 * number, an empty task box), taking the text after the cursor with it.  On
 * an item with no text, a blank line in its place ends the list.  Null when
 * Return should only break the line: no list item, the cursor in the marker,
 * a selection, or a code block.
 */
export function continueList(value: string, start: number, end: number): Edit | null {
  if (start !== end) return null;
  const lineStart = value.lastIndexOf("\n", start - 1) + 1;
  const found = value.indexOf("\n", start);
  const lineEnd = found === -1 ? value.length : found;
  const line = value.slice(lineStart, lineEnd);

  const m = ITEM.exec(line);
  if (!m || BREAK.test(line)) return null;
  if (start - lineStart < m[0].length) return null;
  const fences = value
    .slice(0, lineStart)
    .split("\n")
    .filter((l) => FENCE.test(l)).length;
  if (fences % 2 === 1) return null;

  if (line.slice(m[0].length).trim() === "") {
    // A blank line, then the cursor: text on the line straight after an item
    // would join that item's paragraph
    return { from: lineStart, to: lineEnd, insert: "\n", selStart: lineStart + 1, selEnd: lineStart + 1 };
  }

  const [, indent, bullet, num, delim, space, task] = m;
  const marker = num === undefined ? bullet : String(Number(num) + 1) + delim;
  const insert = "\n" + indent + marker + space + (task ? "[ ]" + task.slice(3) : "");
  const cursor = start + insert.length;
  return { from: start, to: start, insert, selStart: cursor, selEnd: cursor };
}
