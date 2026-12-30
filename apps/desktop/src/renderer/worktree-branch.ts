import type { WorkspaceBranchResponse, WorkspaceRemoveRequest } from "@haarness/sdk";

/** The server tells what deleting a worktree's branch would lose, and takes
 * `forceDeleteBranch`. */
export const WORKTREE_BRANCH = "workspace-branch.v1";

/** The branch of a worktree that can be deleted together with it. */
export interface WorktreeBranch {
  name: string;
  /** Commits no other branch has: deleting it loses them. */
  unmerged: number;
}

/** What to offer for the server's answer; null when there is no branch to. */
export function offeredBranch(response: WorkspaceBranchResponse): WorktreeBranch | null {
  return response.branch ? { name: response.branch, unmerged: response.unmergedCommits ?? 0 } : null;
}

/** What deleting the branch means, as a catalog key and its values. */
export function branchNote(branch: WorktreeBranch): [string, Record<string, string | number>] {
  if (!branch.unmerged) return ["Every commit on it is on another branch too.", {}];
  return branch.unmerged === 1
    ? ["Not merged: 1 commit is only on this branch.", {}]
    : ["Not merged: {count} commits are only on this branch.", { count: branch.unmerged }];
}

/** The question asked before commits are lost. */
export function lossWarning(branch: WorktreeBranch): [string, Record<string, string | number>] {
  return branch.unmerged === 1
    ? ["1 commit is only on “{name}”. It is lost when the branch is deleted.", { name: branch.name }]
    : ["{count} commits are only on “{name}”. They are lost when the branch is deleted.", { name: branch.name, count: branch.unmerged }];
}

/** The removal to ask for. The branch goes only when it was picked, and one
 * with commits of its own only when their loss was `accepted` as well. */
export function removalRequest(branch: WorktreeBranch | null, accepted = false): WorkspaceRemoveRequest {
  if (!branch) return { confirm: true };
  return branch.unmerged && accepted
    ? { confirm: true, deleteBranch: true, forceDeleteBranch: true }
    : { confirm: true, deleteBranch: true };
}
