/**
 * What an MCP server asks the person for while one of its tools runs, as the
 * card above the message box holds it: what is filled in so far, what is wrong
 * with it, and what is sent. The server checks an answer again by the same
 * rules (`haarness-protocol`), so a value refused there is refused here first.
 *
 * Nothing typed is written to disk, logged, or put anywhere but the reply to
 * the server that asked.
 */
import { createStore, type SetStoreFunction } from "solid-js/store";
import type * as T from "@haarness/sdk";

/** A server with this capability lists and answers MCP servers' requests. */
export const MCP_ELICITATION = "mcp.elicitation.v1";

/** What a field holds while it is filled in: text as written, a box's state,
 * the place of the option picked, or the places of all those picked. */
export type Entry = string | boolean | number | number[] | null;

/** Why a value cannot be sent: words to translate, with their number. */
export interface Problem {
  text: string;
  count?: number;
}

export interface Draft {
  entries: Entry[];
  /** The person changed something: Escape asks once before dropping it. */
  touched: boolean;
  /** The page was opened from here. */
  opened: boolean;
}

type FieldValue = string | number | boolean | string[];

const pad = (value: number, length = 2) => String(value).padStart(length, "0");

/** A moment as the date and time picker holds it, in this computer's zone. */
function localMoment(value: string): string {
  const at = new Date(value);
  if (Number.isNaN(at.getTime())) return "";
  const day = `${pad(at.getFullYear(), 4)}-${pad(at.getMonth() + 1)}-${pad(at.getDate())}`;
  return `${day}T${pad(at.getHours())}:${pad(at.getMinutes())}:${pad(at.getSeconds())}`;
}

/** What a field starts with: the server's default, or nothing. */
export function startingEntry(input: T.ElicitationInput): Entry {
  switch (input.type) {
    case "text":
      return input.format === "date-time" ? localMoment(input.default ?? "") : (input.default ?? "");
    case "number":
      return input.default == null ? "" : String(input.default);
    case "toggle":
      return !!input.default;
    case "choice": {
      const at = input.options.findIndex((option) => option.value === input.default);
      return at < 0 ? null : at;
    }
    case "choices": {
      const options = input.options ?? [];
      const picked = input.default ?? [];
      return options.length
        ? options.flatMap((option, index) => (picked.includes(option.value) ? [index] : []))
        : picked.join("\n");
    }
  }
}

function fits(format: string, text: string): boolean {
  switch (format) {
    case "email": {
      const parts = text.split("@");
      return parts.length === 2 && !!parts[0] && !!parts[1] && !/\s/u.test(text);
    }
    case "uri":
      return URL.canParse(text);
    case "date": {
      const [, year, month, day] = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text)?.map(Number) ?? [];
      if (!month || !day) return false;
      const date = new Date(0);
      date.setUTCFullYear(year!, month - 1, day);
      return date.getUTCMonth() === month - 1 && date.getUTCDate() === day;
    }
    default:
      return true;
  }
}

const notFormat: Record<string, string> = {
  email: "Enter a full email address",
  uri: "Enter a full web address",
  date: "Enter a full date",
  "date-time": "Enter a full date and time",
};

type Checked = { value?: FieldValue; problem?: Problem };
const wrong = (text: string, count?: number): Checked => ({ problem: count === undefined ? { text } : { text, count } });
/** A required field left blank. */
export const MISSING: Problem = { text: "Fill this in" };

function checkedText(input: T.ElicitationInput & { type: "text" }, text: string): Checked {
  if (input.format === "date-time") {
    const at = new Date(text);
    return Number.isNaN(at.getTime()) ? wrong(notFormat["date-time"]!) : { value: at.toISOString() };
  }
  const value = input.format ? text.trim() : text;
  // Characters as a reader counts code points, not UTF-16 halves.
  const length = [...value].length;
  if (input.minLength != null && length < input.minLength)
    return wrong("Write at least {count} characters", input.minLength);
  if (input.maxLength != null && length > input.maxLength)
    return wrong("Write no more than {count} characters", input.maxLength);
  if (input.format && !fits(input.format, value))
    return wrong(notFormat[input.format] ?? "This value does not fit here");
  return { value };
}

function checkedNumber(input: T.ElicitationInput & { type: "number" }, text: string): Checked {
  if (!/^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i.test(text)) return wrong("This needs a number");
  const value = Number(text);
  if (!Number.isFinite(value)) return wrong("This needs a number");
  if (input.integer && !Number.isInteger(value)) return wrong("Enter a whole number");
  if (input.minimum != null && value < input.minimum) return wrong("Enter {count} or more", input.minimum);
  if (input.maximum != null && value > input.maximum) return wrong("Enter {count} or less", input.maximum);
  // Past this, the number sent would not be the one written.
  if (input.integer && !Number.isSafeInteger(value)) return wrong("This value does not fit here");
  return { value };
}

/** A field's value as it is sent, or what is wrong with it; neither for an
 * optional field left blank. */
export function checkedField(field: T.ElicitationField, entry: Entry | undefined): Checked {
  const input = field.input;
  const blank: Checked = field.required ? { problem: MISSING } : {};
  switch (input.type) {
    case "text": {
      const text = String(entry ?? "");
      return (input.format ? text.trim() : text) ? checkedText(input, text) : blank;
    }
    case "number": {
      const text = String(entry ?? "").trim();
      return text ? checkedNumber(input, text) : blank;
    }
    case "toggle":
      return { value: entry === true };
    case "choice": {
      const option = typeof entry === "number" ? input.options[entry] : undefined;
      return option ? { value: option.value } : blank;
    }
    case "choices": {
      const value = Array.isArray(entry)
        ? (input.options ?? []).flatMap((option, index) => (entry.includes(index) ? [option.value] : []))
        : String(entry ?? "")
            .split("\n")
            .map((line) => line.trim())
            .filter(Boolean);
      if (!value.length && !(field.required && input.minItems)) return blank;
      if (input.minItems != null && value.length < input.minItems)
        return wrong("Pick at least {count}", input.minItems);
      if (input.maxItems != null && value.length > input.maxItems)
        return wrong("Pick no more than {count}", input.maxItems);
      return { value };
    }
  }
}

/** The form's values by field name, or every problem by the field's place. */
export function checkedForm(
  fields: readonly T.ElicitationField[],
  entries: readonly Entry[],
): { content: Record<string, FieldValue>; problems: Record<number, Problem> } {
  const values: [string, FieldValue][] = [];
  const problems: Record<number, Problem> = {};
  fields.forEach((field, index) => {
    const { value, problem } = checkedField(field, entries[index]);
    if (problem) problems[index] = problem;
    else if (value !== undefined) values.push([field.name, value]);
  });
  // Built from entries, so a field a server names `__proto__` is only a name.
  return { content: Object.fromEntries(values), problems };
}

/** Where a page a server asks to open leads, read from the address itself, or
 * nothing when it is not one Pengby opens: `https`, or `http` on this computer,
 * and never with a name and password in it. */
export function pageOrigin(address: string): string | undefined {
  if (!URL.canParse(address)) return undefined;
  const url = new URL(address);
  const here = url.protocol === "http:" && ["127.0.0.1", "localhost"].includes(url.hostname);
  if ((url.protocol !== "https:" && !here) || url.username || url.password) return undefined;
  return url.origin;
}

/** A reply that came too late: the request was answered in another window, or
 * the server stopped waiting. Only the message crosses from the main process. */
export function elicitationGone(error: unknown): boolean {
  return /\bnot found: elicitation\b/i.test(error instanceof Error ? error.message : String(error));
}

type Kept = { connection: string; store: [Draft, SetStoreFunction<Draft>] };
const drafts = new Map<string, Kept>();

/** What is filled in for a request, kept while it waits: another chat, or an
 * approval that comes first, does not lose it. Only in this window's memory. */
export function elicitationDraft(connection: string, asked: T.PendingElicitationInfo) {
  const kept = drafts.get(asked.id);
  if (kept) return kept.store;
  const fields = asked.request.mode === "form" ? asked.request.fields : [];
  const store = createStore<Draft>({
    entries: fields.map((field) => startingEntry(field.input)),
    touched: false,
    opened: false,
  });
  drafts.set(asked.id, { connection, store });
  return store;
}

/** Drops what was filled in for an answered request. */
export function forgetElicitation(id: string) {
  drafts.delete(id);
}

/** Drops what was filled in for requests a server no longer lists. */
export function keepElicitations(connection: string, waiting: readonly { id: string }[]) {
  for (const [id, kept] of drafts)
    if (kept.connection === connection && !waiting.some((asked) => asked.id === id)) drafts.delete(id);
}
