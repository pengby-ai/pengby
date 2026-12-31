import { createStore, type SetStoreFunction } from "solid-js/store";
import type * as T from "@haarness/sdk";
import { t } from "./i18n";
import type { ToolResult } from "./transcript";

/** The server lets this window decide on plans. */
export const PLAN_REVIEWS = "plan-reviews.v1";
/** How the summary of a compaction that keeps an approved plan alone begins. */
const FRESH_CONTEXT = "Fresh context for an approved plan.";

/** A plan an agent presented, and what became of it. */
export interface PresentedPlan {
  kind: "plan";
  title: string;
  summary: string;
  body: string;
  targetAgent?: string;
  switched?: boolean;
  action?: T.PlanReviewAction;
  feedback?: string;
}
export type CheckStatus = "passed" | "failed" | "skipped";
export interface ReportFile {
  path: string;
  additions?: number;
  deletions?: number;
}
/** What an agent says it did. */
export interface CompletionReport {
  kind: "report";
  title: string;
  summary: string;
  body?: string;
  checks: { label: string; status: CheckStatus; detail?: string }[];
  files: ReportFile[];
  nextSteps: string[];
}
export type Presentation = PresentedPlan | CompletionReport;

const record = (value: unknown) =>
  value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : undefined;
const text = (value: unknown) => (typeof value === "string" ? value.trim() : "");
const count = (value: unknown) =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
const list = (value: unknown) => (Array.isArray(value) ? value : []);

/**
 * What a `present` call shows: as its result keeps it, or read from the call
 * itself where no result does (it still waits, or its turn stopped). Both are
 * read the same way, the call's own names (`next_steps`) beside the result's
 * (`nextSteps`), and what cannot be shown is left out. Nothing for a call that
 * says neither a plan nor a report.
 */
export function presentation(args: unknown, metadata?: unknown): Presentation | undefined {
  const shown = record(record(metadata)?.present) ?? record(args);
  const title = text(shown?.title).replace(/\s+/g, " ");
  const summary = text(shown?.summary);
  const body = text(shown?.body);
  if (!shown || !title || !summary) return undefined;
  if (shown.kind === "plan" && body)
    return {
      kind: "plan",
      title,
      summary,
      body,
      targetAgent: text(shown.targetAgent) || text(shown.target_agent) || undefined,
      switched: shown.switched === true,
      action: (text(shown.action) || undefined) as T.PlanReviewAction | undefined,
      feedback: text(shown.feedback) || undefined,
    };
  if (shown.kind !== "report") return undefined;
  return {
    kind: "report",
    title,
    summary,
    body: body || undefined,
    checks: list(shown.checks).flatMap((value) => {
      const check = record(value);
      const label = text(check?.label);
      const status = check?.status;
      if (!label || (status !== "passed" && status !== "failed" && status !== "skipped")) return [];
      return [{ label, status, detail: text(check?.detail) || undefined }];
    }),
    files: list(shown.files).flatMap((value) => {
      const file = record(value);
      const path = text(file?.path);
      return path ? [{ path, additions: count(file?.additions), deletions: count(file?.deletions) }] : [];
    }),
    nextSteps: list(shown.nextSteps ?? shown.next_steps)
      .map(text)
      .filter(Boolean)
      .slice(0, 3),
  };
}

/** A plan or a report as Markdown: what an exported chat holds of it, and
 * what Find searches. */
export function presentationMarkdown(shown: Presentation) {
  const parts = [`**${shown.title}**`, shown.summary];
  if (shown.kind === "report") {
    const marks = { passed: "✓", failed: "✗", skipped: "–" };
    if (shown.checks.length)
      parts.push(
        shown.checks
          .map((check) => `- ${marks[check.status]} ${check.label}${check.detail ? `: ${check.detail}` : ""}`)
          .join("\n"),
      );
    if (shown.files.length) parts.push(shown.files.map((file) => `- \`${file.path}\``).join("\n"));
  }
  if (shown.body) parts.push(shown.body);
  if (shown.kind === "plan" && shown.feedback) parts.push(shown.feedback.replace(/^/gm, "> "));
  return parts.join("\n\n");
}

/** The call ended because its turn did, before anybody decided. */
function stopped(result: ToolResult) {
  return result.output.trim() === "operation cancelled" || record(result.metadata)?.unfinished === true;
}

/** What a row of a `present` call draws. Nothing for a call that failed or
 * was refused: that row reads as any tool's does. */
export function presented(args: unknown, result?: ToolResult) {
  if (result?.is_error && !record(result.metadata)?.present && !stopped(result)) return undefined;
  return presentation(args, result?.metadata);
}

export type PlanTone = "approved" | "changes" | "waiting" | "quiet";

/** What became of a plan, in the reader's words. Without a decision it waits
 * while its turn runs, and was left behind once that ended. */
export function planOutcome(plan: PresentedPlan, waiting: boolean): { text: string; tone: PlanTone } {
  switch (plan.action) {
    case "approve":
      return {
        text:
          plan.switched && plan.targetAgent
            ? t("Approved · Switched to {agent}", { agent: plan.targetAgent })
            : t("Approved"),
        tone: "approved",
      };
    case "approve_clear":
      return { text: t("Approved with fresh context"), tone: "approved" };
    case "revise":
      return { text: t("Changes requested"), tone: "changes" };
    case "dismiss":
      return { text: t("Dismissed"), tone: "quiet" };
    default:
      return waiting
        ? { text: t("Waiting for your response"), tone: "waiting" }
        : { text: t("Stopped"), tone: "quiet" };
  }
}

/** The context an approved plan started over with, without the line that
 * marks it. Nothing for any other compaction. */
export function freshContext(summary: string) {
  return summary.startsWith(FRESH_CONTEXT) ? summary.slice(FRESH_CONTEXT.length).trim() : undefined;
}

/** A decision that came too late: the plan was decided on elsewhere, or its
 * turn stopped. Only the message crosses from the main process. */
export function planGone(error: unknown) {
  return /\bnot found: plan review\b/i.test(error instanceof Error ? error.message : String(error));
}

interface Draft {
  /** The box for what to change is open. */
  writing: boolean;
  feedback: string;
  /** Only the title and the summary show. */
  folded: boolean;
}
type Kept = { connection: string; store: [Draft, SetStoreFunction<Draft>] };
const drafts = new Map<string, Kept>();

/** What is being written about a plan, kept while it waits: another chat, or
 * an approval that comes first, does not lose it. */
export function planDraft(connection: string, id: string) {
  const kept = drafts.get(id);
  if (kept) return kept.store;
  const store = createStore<Draft>({ writing: false, feedback: "", folded: false });
  drafts.set(id, { connection, store });
  return store;
}
export function forgetPlan(id: string) {
  drafts.delete(id);
}
/** Drops what was written about plans a server no longer lists. */
export function keepPlans(connection: string, waiting: readonly { id: string }[]) {
  for (const [id, kept] of drafts)
    if (kept.connection === connection && !waiting.some((plan) => plan.id === id)) drafts.delete(id);
}
