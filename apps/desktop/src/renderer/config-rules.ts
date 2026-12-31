import { applyEdits, modify, parse, type ParseError } from "jsonc-parser";

/**
 * The parts of `pengby.json` Settings edits in place: who may do what
 * without asking (`permission`), and when a long chat is summarized
 * (`compaction`). Comments, order and every other key stay as written.
 */

export type RuleAction = "allow" | "ask" | "deny";
export interface PatternRule {
  pattern: string;
  action: RuleAction;
}
/** What one key of `permission` says: an action for all of a tool, and exceptions by pattern, in the order they are tried. */
export interface ToolRules {
  /** The action for whatever no pattern names; undefined leaves Pengby's own default. */
  all?: RuleAction;
  patterns: PatternRule[];
}
export type PermissionRules = Map<string, ToolRules>;

const FORMAT = { formattingOptions: { insertSpaces: true, tabSize: 2, eol: "\n" } };

export function readAction(value: unknown): RuleAction | undefined {
  const word = typeof value === "string" ? value.toLowerCase() : "";
  return word === "allow" || word === "ask" || word === "deny" ? word : undefined;
}

/** A configuration text as a value; an empty file holds nothing yet. */
export function readConfig(text: string): Record<string, unknown> {
  if (!text.trim()) return {};
  const errors: ParseError[] = [];
  const value = parse(text, errors, { allowTrailingComma: true });
  if (errors.length || !value || typeof value !== "object" || Array.isArray(value))
    throw new Error("This configuration file has a syntax error. Fix it before changing settings here.");
  return value as Record<string, unknown>;
}

const isTable = (value: unknown): value is Record<string, unknown> =>
  !!value && typeof value === "object" && !Array.isArray(value);

export function permissionRules(config: Record<string, unknown>): PermissionRules {
  const rules: PermissionRules = new Map();
  const written = config.permission;
  const everything = readAction(written);
  if (everything) rules.set("*", { all: everything, patterns: [] });
  if (!isTable(written)) return rules;
  for (const [tool, value] of Object.entries(written)) {
    const all = readAction(value);
    if (all) rules.set(tool, { all, patterns: [] });
    else if (isTable(value)) {
      const read = Object.entries(value).flatMap(([pattern, action]) => {
        const known = readAction(action);
        return known ? [{ pattern, action: known }] : [];
      });
      // The last rule that matches counts, so a catch-all hides what stands before it.
      const last = read.findLastIndex((rule) => rule.pattern === "*");
      rules.set(tool, { all: read[last]?.action, patterns: read.slice(last + 1) });
    }
  }
  return rules;
}

/** Whether `pattern` (`*` any text, `?` one character) takes in `text`. */
export function covers(pattern: string, text: string) {
  const expression = pattern
    .split(/(\\[*?]|[*?])/)
    .map((part) =>
      part === "*" ? "[\\s\\S]*" : part === "?" ? "[\\s\\S]" : part.replace(/^\\([*?])$/, "$1").replace(/[.*+?^${}()|[\]\\]/g, "\\$&"),
    )
    .join("");
  return new RegExp(`^${expression}$`).test(text);
}

/** What a tool does by these rules when no pattern of its own matches: the last key that names it. */
export function toolAction(rules: PermissionRules, tool: string): RuleAction | undefined {
  let action: RuleAction | undefined;
  for (const [key, value] of rules) if (value.all && covers(key, tool)) action = value.all;
  return action;
}

const edit = (text: string, path: (string | number)[], value: unknown, index?: number) =>
  applyEdits(text, modify(text, path, value, { ...FORMAT, ...(index === undefined ? {} : { getInsertionIndex: () => index }) }));

/** The text ready for a rule: `permission` a table, whatever short form it had. */
function withTable(text: string) {
  const base = text.trim() ? text : "{}\n";
  const written = readConfig(base).permission;
  if (isTable(written)) return base;
  const all = readAction(written);
  return edit(base, ["permission"], all ? { "*": all } : {});
}

/** Sets what a tool does without a pattern, or (undefined) gives it back to the default. */
export function setToolAction(text: string, tool: string, action: RuleAction | undefined): string {
  let next = withTable(text);
  const table = readConfig(next).permission as Record<string, unknown>;
  const now = table[tool];
  if (isTable(now)) {
    const rest = Object.keys(now).filter((key) => key !== "*");
    if (action === undefined && !rest.length) next = edit(next, ["permission", tool], undefined);
    else {
      // A catch-all further down would hide the patterns before it: it goes first.
      if ("*" in now) next = edit(next, ["permission", tool, "*"], undefined);
      if (action) next = edit(next, ["permission", tool, "*"], action, 0);
    }
  } else if (action || now !== undefined)
    next = edit(next, ["permission", tool], action, tool === "*" ? 0 : undefined);
  return tidy(next);
}

/** Adds a rule for a pattern, or changes the one there is. */
export function setPattern(text: string, tool: string, pattern: string, action: RuleAction): string {
  let next = withTable(text);
  const table = readConfig(next).permission as Record<string, unknown>;
  const now = table[tool];
  if (!isTable(now)) {
    const all = readAction(now);
    return edit(next, ["permission", tool], { ...(all ? { "*": all } : {}), [pattern]: action });
  }
  if (pattern in now) return edit(next, ["permission", tool, pattern], action);
  // The last match counts: a wider rule goes before the narrower ones it takes in, which keep their say.
  const keys = Object.keys(now);
  const narrower = keys.findIndex((key) => key !== "*" && covers(pattern, key));
  next = edit(next, ["permission", tool, pattern], action, narrower < 0 ? keys.length : narrower);
  return next;
}

export function removePattern(text: string, tool: string, pattern: string): string {
  const now = (readConfig(text).permission as Record<string, unknown> | undefined)?.[tool];
  if (!isTable(now) || !(pattern in now)) return text;
  const rest = Object.keys(now).filter((key) => key !== pattern);
  if (!rest.length) return tidy(edit(text, ["permission", tool], undefined));
  // A catch-all alone reads better as the tool's action.
  if (rest.length === 1 && rest[0] === "*") return edit(text, ["permission", tool], now["*"]);
  return edit(text, ["permission", tool, pattern], undefined);
}

/** No empty `permission` stays behind the last rule. */
function tidy(text: string) {
  const left = readConfig(text).permission;
  return isTable(left) && !Object.keys(left).length ? edit(text, ["permission"], undefined) : text;
}

// ---------------------------------------------------------------- compaction

export interface Compaction {
  enabled: boolean;
  /** The share of the context window that may fill before older messages are summarized. */
  threshold: number;
  /** Tokens kept free at least, when set. */
  reserve?: number;
}
export const COMPACTION_DEFAULT: Compaction = { enabled: true, threshold: 0.85 };
export type CompactionMode = "automatic" | "percent" | "tokens" | "off";

const amount = (value: unknown) => (typeof value === "number" && Number.isFinite(value) ? value : undefined);

export function readCompaction(...layers: Record<string, unknown>[]): Compaction {
  const result: Compaction = { ...COMPACTION_DEFAULT };
  for (const layer of layers) {
    const value = layer.compaction;
    if (!isTable(value)) continue;
    if (typeof value.enabled === "boolean") result.enabled = value.enabled;
    const threshold = amount(value.threshold);
    if (threshold !== undefined && threshold > 0 && threshold <= 1) result.threshold = threshold;
    const reserve = amount(value.reserve_output);
    if (reserve !== undefined && reserve >= 0) result.reserve = reserve;
  }
  return result;
}

export const compactionMode = (value: Compaction): CompactionMode =>
  !value.enabled
    ? "off"
    : value.reserve !== undefined
      ? "tokens"
      : value.threshold === COMPACTION_DEFAULT.threshold
        ? "automatic"
        : "percent";

/** Writes one of the four choices, leaving what else `compaction` holds. */
export function setCompaction(
  text: string,
  mode: CompactionMode,
  value: { percent?: number; tokens?: number } = {},
): string {
  let next = text.trim() ? text : "{}\n";
  const put = (key: string, entry: unknown) => {
    const now = readConfig(next).compaction;
    if (entry === undefined && !(isTable(now) && key in now)) return;
    next = edit(next, ["compaction", key], entry);
  };
  put("enabled", mode === "off" ? false : undefined);
  if (mode !== "off") {
    put("threshold", mode === "percent" ? Math.round(value.percent ?? 85) / 100 : mode === "tokens" ? 1 : undefined);
    put("reserve_output", mode === "tokens" ? Math.round(value.tokens ?? 32_000) : undefined);
  }
  const left = readConfig(next).compaction;
  return isTable(left) && !Object.keys(left).length ? edit(next, ["compaction"], undefined) : next;
}

/**
 * How full a chat may get before it is summarized, in tokens, as the server
 * works it out: room for the model's own answer always stays free, up to
 * half of its window, whatever is set.
 */
export function compactionTrigger(value: Compaction, model: { window: number; output?: number }) {
  const answer = model.output && model.output > 0 ? model.output : Math.min(32_000, Math.floor(model.window / 4));
  const reserve = Math.min(Math.max(value.reserve ?? answer, answer), Math.floor(model.window / 2));
  return Math.min(model.window - reserve, Math.floor(model.window * value.threshold));
}
