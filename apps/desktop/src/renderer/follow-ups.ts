import type { FollowUp } from "@haarness/sdk";

export const FOLLOW_UPS = "followups.v1";
/** What the server takes for one line. */
export const TITLE_LIMIT = 300;

/** `/followups` as it was typed: the list, or a line to add to it. */
export function followUpCommand(draft: string): { kind: "list" } | { kind: "add"; title: string } | { kind: "help" } | undefined {
  const match = /^\/(?:followups?|fu)(?:\s+([\s\S]*))?$/i.exec(draft.trim());
  if (!match) return;
  const rest = match[1]?.trim() ?? "";
  if (!rest || /^(list|ls)$/i.test(rest)) return { kind: "list" };
  const added = /^(?:add|new)\s+([\s\S]+)$/i.exec(rest);
  const title = added?.[1].trim().replace(/\s+/g, " ");
  return title ? { kind: "add", title } : { kind: "help" };
}

/** The first message of a chat about it, for the person to send. */
export const followUpOpening = (item: Pick<FollowUp, "key" | "title" | "notes">) =>
  `${item.title} (${item.key})` + (item.notes ? "\n\n" + item.notes : "");

/** What is open, the one noted first on top, and what is not any more, the
 * latest first. */
export function followUpLists(items: readonly FollowUp[]) {
  const number = (item: FollowUp) => Number(item.key.replace(/^\D+/, "")) || 0;
  return {
    open: items.filter((item) => item.status === "open").sort((a, b) => number(a) - number(b)),
    over: items.filter((item) => item.status !== "open").sort((a, b) => b.updatedAt.localeCompare(a.updatedAt)),
  };
}

/** The list with `item` as the server or the person has it now. */
export const withFollowUp = (items: readonly FollowUp[], item: FollowUp) =>
  items.some((known) => known.id === item.id) ? items.map((known) => (known.id === item.id ? item : known)) : [...items, item];
