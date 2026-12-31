import type { Item } from "@haarness/sdk";
import { presentation } from "./presentation";
import { toolName } from "./transcript";

/** Longer than this, a step is read in its report, not in an empty box. */
const LONGEST = 160;
const EDITS = new Set(["edit", "write", "multiedit", "apply_patch"]);

export interface NextPrompt {
  /** The turn it follows, which has to have ended well. */
  turn: string;
  /** The words, or a catalog key for them. */
  text: string;
  hint?: boolean;
}

/**
 * What to ask next, from the end of a chat: the first next step of the
 * report its last turn made, or, after changes that nothing has tested, to
 * run the tests. Nothing after an error, or when the agent asked something.
 */
export function nextPrompt(items: readonly Item[]): NextPrompt | undefined {
  const asked = items.findLastIndex((item) => item.data.type === "user_message" && !item.data.synthetic);
  if (asked < 0) return;
  const answer = items.slice(asked + 1);
  const turn = answer.findLast((item) => item.turnId)?.turnId;
  if (!turn || answer.some((item) => item.data.type === "error")) return;
  const results = new Map(answer.flatMap((item) => (item.data.type === "tool_result" ? [[item.data.call_id, item.data] as const] : [])));
  let edited = false, tested = false;
  for (const item of answer.toReversed()) {
    if (item.data.type !== "tool_call") continue;
    const name = toolName(item.data.name), result = results.get(item.data.call_id);
    if (name === "present" && !result?.is_error) {
      const shown = presentation(item.data.arguments, result?.metadata);
      if (shown?.kind === "report") {
        const step = shown.nextSteps[0]?.replace(/\s+/g, " ");
        return step && step.length <= LONGEST ? { turn, text: step } : undefined;
      }
    }
    if (EDITS.has(name) && result && !result.is_error) edited = true;
    if (name === "bash" && /\b(test|tests|spec|check|pytest|vitest|jest)\b/.test(JSON.stringify(item.data.arguments))) tested = true;
  }
  const last = answer.findLast((item) => item.data.type === "assistant_message" && !item.data.note)?.data;
  if (!edited || tested || last?.type !== "assistant_message" || /[?？؟]\s*$/.test(last.text)) return;
  return { turn, text: "Run the tests and fix what fails", hint: true };
}
