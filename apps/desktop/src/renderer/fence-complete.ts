import { applyEdit, type TextEdit } from "./list-continue";

/*
 * Code blocks in a message box: Enter on a line that opens one (``` or ~~~,
 * a language if you like) writes the closing line too and leaves the caret
 * between the two. One step of the undo history, and nothing where the block
 * is closed already.
 */

const OPENING = /^( {0,3})(`{3,}|~{3,})[ \t]*([\w+#./-]*)[ \t]*$/;

/** The fence the caret's line opens, with the caret at that line's end. */
function openingAt(value: string, start: number, end: number) {
  if (start !== end || (start < value.length && value[start] !== "\n")) return undefined;
  const from = value.lastIndexOf("\n", start - 1) + 1;
  const match = OPENING.exec(value.slice(from, start));
  if (!match) return undefined;
  const [, indent, fence] = match;
  const closes = (line: string, open: string) => {
    const mark = /^ {0,3}(`{3,}|~{3,})[ \t]*$/.exec(line);
    return !!mark && mark[1][0] === open[0] && mark[1].length >= open.length;
  };
  // Inside a block already open, this line is its end, or its text.
  let open: string | undefined;
  for (const line of value.slice(0, from).split("\n").slice(0, -1)) {
    if (open) {
      if (closes(line, open)) open = undefined;
    } else open = /^ {0,3}(`{3,}|~{3,})[^`]*$/.exec(line)?.[1];
  }
  if (open) return undefined;
  // One below closes it: the next fence line there is bare, and no other block opens before it.
  for (const line of value.slice(start + 1).split("\n")) {
    if (closes(line, fence)) return undefined;
    if (/^ {0,3}(`{3,}|~{3,})/.test(line)) break;
  }
  return { indent, fence };
}

/** Whether Enter here opens a code block, rather than sending or only breaking the line. */
export const opensFence = (value: string, start: number, end: number) => !!openingAt(value, start, end);

/** The edit Enter makes there: an empty line inside, and the closing fence under it. */
export function completeFence(value: string, start: number, end: number): TextEdit | undefined {
  const opening = openingAt(value, start, end);
  if (!opening) return undefined;
  const { indent, fence } = opening;
  return { from: start, to: end, insert: `\n${indent}\n${indent}${fence}`, caret: start + 1 + indent.length };
}

export function fenceNewline(box: HTMLTextAreaElement) {
  const edit = completeFence(box.value, box.selectionStart, box.selectionEnd);
  if (edit) applyEdit(box, edit);
  return !!edit;
}
