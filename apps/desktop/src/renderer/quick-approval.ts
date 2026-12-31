import type { PendingPermissionInfo } from "@haarness/sdk";
import { isExplicitPermission } from "../chrome";
import { longText } from "./approval-text";
import { engineTitles, permissionCategory, permissionTitles } from "./approval-title";
import { isComputerPermission } from "./computer-use";
import { approvalAnswers, engineChanges, engineReason, engineSubject } from "./engine-approval";
import { changeRows, permissionCommand, toolChanges, type Change } from "./transcript";

/** Lines of a change the menu bar's panel has room for. */
const CHANGE_LINES = 60;
/** What only its card in the chat explains: where it goes, for how long, or
 * a picture of it. */
const NEEDS_CARD = new Set([
  "agent_switch",
  "browser",
  "browser_site",
  "multiple",
  "computer",
  "delegate_harness",
  "team_spawn",
  "workflow",
]);

/** An approval as the menu bar's panel shows it. */
export interface QuickApproval {
  /** A catalog key and its values. */
  title: string;
  engine: string;
  /** The command, file, address or folder it is about. */
  subject: string;
  changes: Change[];
  reason?: string;
  /** Everything the person would weigh fits here, so it can be allowed here.
   * Anything else is allowed only from its chat; it can always be denied. */
  whole: boolean;
}

const record = (value: unknown) =>
  value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : undefined;

export function quickApproval(permission: PendingPermissionInfo): QuickApproval {
  const category = permissionCategory(permission);
  const engine = permission.engineName ?? "";
  const detail = record(permission.detail);
  const subject = engine ? engineSubject(permission.detail) : permissionCommand(permission.detail);
  const changes = !["edit", "write"].includes(category)
    ? []
    : engine
      ? engineChanges(permission.detail)
      : toolChanges(category, permission.detail);
  const elsewhere =
    typeof detail?.path === "string" &&
    ["read", "edit"].includes(category) &&
    (permission.patterns ?? []).some((pattern) => pattern !== detail.path);
  const whole =
    !!subject &&
    !longText(subject) &&
    !NEEDS_CARD.has(category) &&
    category in permissionTitles &&
    !isExplicitPermission(permission) &&
    !isComputerPermission(permission) &&
    // A script it runs, a link that leads elsewhere, a part Pengby could not
    // read or a rule that asked: the card says so, and there is no room here.
    !permission.script &&
    !elsewhere &&
    !(detail && "__readLimit" in detail) &&
    !permission.hookAsked &&
    !permission.overrideReason?.trim() &&
    (!["edit", "write"].includes(category) || changes.length > 0) &&
    changes.reduce((sum, change) => sum + changeRows(change).length, 0) <= CHANGE_LINES &&
    (!engine || !permission.options?.length || approvalAnswers(permission.options).allow?.kind === "allow_once");
  return {
    title: engine
      ? (engineTitles[category] ?? "{engine} is asking you first")
      : (permissionTitles[category] ?? "Permission needed"),
    engine,
    subject,
    changes,
    reason: engine ? engineReason(permission.detail, permission.overrideReason) : undefined,
    whole,
  };
}
