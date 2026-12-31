import type { Item, PendingQuestionInfo } from "@haarness/sdk";

/** Whether a question asks which criteria a goal is held to. */
export const asksGoalCriteria = (question: Pick<PendingQuestionInfo, "callId">, items: readonly Item[]) =>
  !!question.callId &&
  items.some(({ data }) => data.type === "tool_call" && data.call_id === question.callId && data.name === "propose_goal_criteria");

/**
 * The words sent for a question. One that takes several answers sends the
 * marked choices and then what was typed; one that takes a single answer
 * sends the one shown. A goal's criteria go as a list: each is met on its
 * own, and one may have a comma in it.
 */
export function questionAnswer(question: Pick<PendingQuestionInfo, "multiple">, choices: readonly string[], typed: string, criteria = false) {
  if (!question.multiple) return typed.trim() || choices[0] || "";
  const answers = [...choices, typed.trim()].filter(Boolean);
  return criteria && answers.length ? JSON.stringify(answers) : answers.join(", ");
}
