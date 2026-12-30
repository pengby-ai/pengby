/*
 * Markdown lists in a message box: a new line inside an item starts the next
 * one, and the numbers after it follow. Pure text in, one edit out, so the
 * box can make it a single step of its undo history.
 */

/** Replaces `from`–`to` with `insert` and puts the caret at `caret` of the result. */
export interface TextEdit {
  from: number;
  to: number;
  insert: string;
  caret: number;
}

type Item = { indent: string; marker: string; number?: number; stop?: string; gap: string; task?: string; text: string };

function readItem(line: string): Item | undefined {
  const match = /^([ \t]*)(?:([-*+])|(\d{1,9})([.)]))([ \t]+)(?:(\[[ xX]\])[ \t]+)?(.*)$/.exec(line);
  if (!match) return undefined;
  const [, indent, bullet, number, stop, gap, task, text] = match;
  // `* * *` and `- - -` draw a rule across the page.
  if (bullet && !text.replace(new RegExp(`[\\${bullet}\\s]`, "g"), "") && text.includes(bullet)) return undefined;
  return bullet
    ? { indent, marker: bullet, gap, task, text }
    : { indent, marker: number + stop, number: Number(number), stop, gap, task, text };
}

/** Whether the line at `start` is inside a fenced code block, where `- ` is code. */
function inFence(value: string, start: number) {
  let fence: string | undefined;
  for (const line of value.slice(0, start).split("\n").slice(0, -1)) {
    const mark = /^ {0,3}(`{3,}|~{3,})(.*)$/.exec(line);
    if (!mark) continue;
    if (!fence) fence = mark[1];
    else if (mark[1][0] === fence[0] && mark[1].length >= fence.length && !mark[2].trim()) fence = undefined;
  }
  return fence !== undefined;
}

/** The list item the caret's line is, when a new line there belongs to the list. */
function itemAt(value: string, start: number) {
  const from = value.lastIndexOf("\n", start - 1) + 1;
  const next = value.indexOf("\n", start);
  const to = next < 0 ? value.length : next;
  const line = value.slice(from, to);
  const item = readItem(line);
  // Before or inside the marker, a new line is only a new line.
  if (!item || start - from < line.length - item.text.length || inFence(value, from)) return undefined;
  return { item, from, to };
}

/** Whether the caret stands in an item with nothing in it, which Enter ends the list at. */
export function atEmptyItem(value: string, start: number, end: number) {
  return start === end && itemAt(value, start)?.item.text.trim() === "";
}

/**
 * What a new line typed over `start`–`end` does inside a list: starts the
 * next item with whatever followed the caret, and numbers the items after it
 * on from there; on an item with nothing in it, takes the marker away, which
 * ends the list. Undefined anywhere else, where a new line is only that.
 */
export function continueList(value: string, start: number, end: number): TextEdit | undefined {
  const at = itemAt(value, start);
  if (!at) return undefined;
  const { item, from, to } = at;
  if (!item.text.trim() && start === end) return { from, to, insert: "", caret: from };
  const number = item.number === undefined ? undefined : item.number + 1;
  const marker = number === undefined ? item.marker : number + item.stop!;
  const lead = "\n" + item.indent + marker + item.gap + (item.task ? "[ ] " : "");
  const rest = /^[ \t]*/.exec(value.slice(end))![0].length;
  let stop = end + rest;
  let insert = lead;
  if (number !== undefined) {
    const lineEnd = value.indexOf("\n", stop);
    if (lineEnd >= 0) {
      const renumbered = renumber(value.slice(lineEnd + 1), item, number + 1);
      if (renumbered) {
        insert += value.slice(stop, lineEnd + 1) + renumbered.text;
        stop = lineEnd + 1 + renumbered.length;
      }
    }
  }
  return { from: start, to: stop, insert, caret: start + lead.length };
}

/** The items at `after`'s start that go on `list`, numbered from `number`:
 * their new text and how much of `after` it replaces, or nothing to change. */
function renumber(after: string, list: Item, number: number) {
  let at = 0;
  let written = "";
  let changed: { text: string; length: number } | undefined;
  for (const line of after.split("\n")) {
    const item = readItem(line);
    const sibling = item?.number !== undefined && item.indent === list.indent && item.stop === list.stop;
    // What an item holds is indented under it; anything else ends the list.
    if (!sibling && !(line.trim() && line.startsWith(list.indent) && /^[ \t]/.test(line.slice(list.indent.length)))) break;
    const next = sibling ? line.replace(/\d+/, String(number)) : line;
    written += next;
    at += line.length;
    if (sibling) {
      if (next !== line) changed = { text: written, length: at };
      number += 1;
    }
    written += "\n";
    at += 1;
  }
  return changed;
}

/** Makes `edit` in a message box as typing would: one step to undo, with its `input` event. */
export function applyEdit(box: HTMLTextAreaElement, edit: TextEdit) {
  box.setSelectionRange(edit.from, edit.to);
  const done = edit.insert
    ? document.execCommand("insertText", false, edit.insert)
    : edit.from === edit.to || document.execCommand("delete");
  if (!done) {
    box.setRangeText(edit.insert, edit.from, edit.to, "end");
    box.dispatchEvent(new InputEvent("input", { bubbles: true }));
  }
  box.setSelectionRange(edit.caret, edit.caret);
}

/** A new line typed in `box`, taken here when it goes on or ends a list. */
export function listNewline(box: HTMLTextAreaElement) {
  const edit = continueList(box.value, box.selectionStart, box.selectionEnd);
  if (edit) applyEdit(box, edit);
  return !!edit;
}
