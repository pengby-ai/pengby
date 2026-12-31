/**
 * What an approval card shows of a request an external engine raised: the
 * engine's own answers, sorted into the card's places, and the files its
 * change touches. Labels are the engine's; what they do is their `kind`.
 */
import type { FileDiff, PendingPermissionInfo, PermissionOptionInfo, PermissionReply } from "@haarness/sdk";
import { approvalParts } from "./approval-text";
import type { Change } from "./transcript";

const allows = (option: PermissionOptionInfo) => option.kind === "allow_once" || option.kind === "allow_always";
const rejects = (option: PermissionOptionInfo) => option.kind === "reject_once" || option.kind === "reject_always";

export interface ApprovalAnswers {
  /** The answer that lets this one request through, else the least lasting yes. */
  allow?: PermissionOptionInfo;
  decline?: PermissionOptionInfo;
  /** Every other answer, in the engine's order. */
  more: PermissionOptionInfo[];
}
export function approvalAnswers(options: readonly PermissionOptionInfo[]): ApprovalAnswers {
  const allow = options.find((option) => option.kind === "allow_once") ?? options.find(allows);
  const decline = options.find((option) => option.kind === "reject_once") ?? options.find(rejects);
  return { allow, decline, more: options.filter((option) => option !== allow && option !== decline) };
}
/** The reply that gives the engine `option`. One that is neither a yes nor
 * a no lets the engine go on with it. */
export const optionReply = (option: PermissionOptionInfo): PermissionReply => ({
  decision: option.kind === "allow_always" ? "always" : rejects(option) ? "reject" : "once",
  optionId: option.id,
});
/** The reply that lets a request through this once, or turns it down. */
export function onceReply(permission: Pick<PendingPermissionInfo, "engineName" | "options">, allow: boolean): PermissionReply {
  const own = permission.engineName && permission.options?.length ? approvalAnswers(permission.options) : undefined;
  const option = allow ? own?.allow : own?.decline;
  return option ? optionReply(option) : { decision: allow ? "once" : "reject" };
}
/** An engine's label as plain text, with nothing in it unseen. */
export const plainLabel = (text: string) =>
  approvalParts(text)
    .map((part) => part.text)
    .join("");
/** Whether an answer reads in full on a button of the card's one row. What is
 * allowed, and for how long, is never cut short: a longer one goes in the menu. */
export const fitsButton = (label: string) => [...label].length <= 32;

const record = (value: unknown) =>
  value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : undefined;
const text = (value: unknown) => (typeof value === "string" && value.trim() ? value : undefined);

/** The files an engine's request would change, as it reported them. */
export function engineChanges(detail: unknown): Change[] {
  const diffs = record(detail)?.diffs;
  if (!Array.isArray(diffs)) return [];
  return diffs.flatMap((value): Change[] => {
    const diff = record(value) as Partial<FileDiff> | undefined;
    if (!diff?.file) return [];
    if (diff.patch) return [{ path: diff.file, patch: diff.patch }];
    // Neither is there for a binary file or one too large to send.
    return diff.before == null && diff.after == null
      ? []
      : [{ path: diff.file, before: diff.before ?? "", after: diff.after ?? "" }];
  });
}
/** What an engine asks about, as text: its command, files or address, else
 * its own words for it with what it would hand its tool. */
export function engineSubject(detail: unknown): string {
  const value = record(detail);
  if (!value) return "";
  const paths = Array.isArray(value.paths) ? value.paths.filter((path): path is string => !!text(path)) : [];
  const named = text(value.command) ?? (paths.length ? paths.join("\n") : text(value.path)) ?? text(value.url);
  if (named) return named;
  const input = record(value.input);
  return [
    text(value.description) ?? text(value.tool),
    ...Object.entries(input ?? {}).map(
      ([key, item]) => `${key}: ${typeof item === "string" ? item : JSON.stringify(item)}`,
    ),
  ]
    .filter(Boolean)
    .join("\n");
}
/** Why the engine says it asks, when that adds to what it asks about. */
export function engineReason(detail: unknown, overrideReason?: string | null) {
  const reason = text(record(detail)?.reason)?.trim();
  return reason && !overrideReason?.includes(reason) && reason !== engineSubject(detail).trim() ? reason : undefined;
}
