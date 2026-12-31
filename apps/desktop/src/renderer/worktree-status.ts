import type { WorkspaceBranchResponse } from "@haarness/sdk";
import type { Recent } from "../shared";

/** What removing a worktree would lose, once the server has said. */
export type WorktreeSafety =
  /** Nothing: one click removes it. */
  | { kind: "safe"; branch?: string }
  /** Commits only its branch has. The branch can stay. */
  | { kind: "unmerged"; commits: number; branch?: string }
  /** Files that were never committed. */
  | { kind: "dirty"; files: number }
  /** Its folder is gone: only the entry is left. */
  | { kind: "missing" }
  /** Made outside Pengby, which leaves it alone. */
  | { kind: "foreign" }
  | { kind: "unknown" };

export function worktreeSafety(location: Recent, told: WorkspaceBranchResponse | undefined): WorktreeSafety {
  const checkout = location.checkout;
  if (!checkout?.managed) return { kind: "foreign" };
  if (!checkout.exists) return { kind: "missing" };
  // A server that does not say what is uncommitted leaves nothing to call safe.
  if (!told || told.uncommittedFiles == null) return { kind: "unknown" };
  if (told.uncommittedFiles > 0) return { kind: "dirty", files: told.uncommittedFiles };
  const branch = told.branch ?? undefined;
  if (told.unmergedCommits) return { kind: "unmerged", commits: told.unmergedCommits, branch };
  return { kind: "safe", branch };
}

/** `path` as seen from the project's folder: `../app-fix`, `.pengby/fix`. */
export function relativePath(root: string, path: string) {
  const separator = root.includes("\\") && !root.includes("/") ? "\\" : "/";
  const from = root.split(separator).filter(Boolean);
  const to = path.split(separator).filter(Boolean);
  let shared = 0;
  while (shared < from.length && shared < to.length && from[shared] === to[shared]) shared++;
  // Nothing in common, or so far apart that the way there says less.
  if (!shared || from.length - shared > 2) return path;
  return [...Array<string>(from.length - shared).fill(".."), ...to.slice(shared)].join(separator) || ".";
}
