import type { VcsBranch, VcsBranchesResponse } from "@haarness/sdk";

export const BRANCHES = "vcs-branches.v1";

/** Rows drawn at most: a list to filter, not to scroll through. */
const SHOWN = 100;

export interface BranchRows {
  local: VcsBranch[];
  remote: VcsBranch[];
  /** Matches left out for room. */
  more: number;
}

/** A remote branch's name without its remote. */
export const shortBranch = (branch: Pick<VcsBranch, "name" | "remote">) =>
  branch.remote && branch.name.startsWith(branch.remote + "/") ? branch.name.slice(branch.remote.length + 1) : branch.name;

/**
 * The branches whose names have every typed word, the current one first. A
 * remote branch that a local one follows, or that has the name of one, is that
 * local one: switching to it opens the local branch.
 */
export function branchRows(listing: VcsBranchesResponse | undefined, query: string): BranchRows {
  const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const matches = (branch: VcsBranch) => words.every((word) => branch.name.toLowerCase().includes(word));
  const all = listing?.branches ?? [];
  const followed = new Set(all.flatMap((branch) => (!branch.remote && branch.upstream ? [branch.upstream] : [])));
  const here = new Set(all.flatMap((branch) => (branch.remote ? [] : [branch.name])));
  const local = all.filter((branch) => !branch.remote && matches(branch));
  const remote = all.filter(
    (branch) =>
      branch.remote &&
      shortBranch(branch) !== "HEAD" &&
      !followed.has(branch.name) &&
      !here.has(shortBranch(branch)) &&
      matches(branch),
  );
  local.sort((a, b) => Number(b.current) - Number(a.current));
  const shown = local.slice(0, SHOWN);
  const rest = remote.slice(0, Math.max(0, SHOWN - shown.length));
  return { local: shown, remote: rest, more: local.length + remote.length - shown.length - rest.length };
}

/** Why Git would refuse `name` for a new branch, as a catalog key, or
 * nothing. Git itself has the last word. */
export function branchNameProblem(name: string, listing: VcsBranchesResponse | undefined): string | undefined {
  if (!name) return;
  if (
    /[\s~^:?*[\\\x00-\x1f\x7f]/.test(name) ||
    /\.\.|@\{|\/\/|^[-/.]|[/.]$|\.lock$|\/\./.test(name) ||
    name === "@"
  )
    return "Git does not take this name.";
  if (listing?.branches.some((branch) => !branch.remote && branch.name === name)) return "This branch exists already.";
}

/** What is not committed in the folder, or nothing to say. */
export const uncommitted = (listing: VcsBranchesResponse | undefined) =>
  listing?.dirty ? (listing.changedFiles ?? 0) + (listing.untrackedFiles ?? 0) : 0;

/** What the server says after the kind of refusal it is, which the place it
 * is shown in already tells. */
export const plainRefusal = (said: string) =>
  said.replace(/^(?:conflict|permission denied|invalid request|not found): (.)/i, (_, first: string) => first.toUpperCase());
