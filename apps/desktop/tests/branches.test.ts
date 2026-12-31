import assert from "node:assert/strict";
import test from "node:test";
import type { VcsBranch, VcsBranchesResponse } from "@haarness/sdk";
import { branchNameProblem, branchRows, plainRefusal, uncommitted } from "../src/renderer/branches";
import { relativePath, worktreeSafety } from "../src/renderer/worktree-status";
import type { Recent } from "../src/shared";

const branch = (name: string, more: Partial<VcsBranch> = {}) => ({ name, current: false, commit: "c", ...more }) as VcsBranch;
const listing = (...branches: VcsBranch[]) => ({ repository: true, branches }) as VcsBranchesResponse;
const all = listing(
  branch("fix/login"),
  branch("main", { current: true, upstream: "origin/main" }),
  branch("topic"),
  branch("origin/HEAD", { remote: "origin" }),
  branch("origin/main", { remote: "origin" }),
  branch("origin/topic", { remote: "origin" }),
  branch("origin/fix/menu", { remote: "origin" }),
);
const names = (query: string) => {
  const rows = branchRows(all, query);
  return [rows.local.map((row) => row.name), rows.remote.map((row) => row.name)];
};

test("the current branch is first and a remote branch that is here already is not told twice", () => {
  assert.deepEqual(names(""), [["main", "fix/login", "topic"], ["origin/fix/menu"]]);
});

test("every word typed has to be in the name", () => {
  assert.deepEqual(names("FIX"), [["fix/login"], ["origin/fix/menu"]]);
  assert.deepEqual(names("fix menu"), [[], ["origin/fix/menu"]]);
  assert.deepEqual(names("nothing"), [[], []]);
  assert.deepEqual(branchRows(undefined, ""), { local: [], remote: [], more: 0 });
});

test("a long list is cut and says by how much", () => {
  const rows = branchRows(listing(...Array.from({ length: 90 }, (_, at) => branch("b" + at)), ...Array.from({ length: 30 }, (_, at) => branch("origin/r" + at, { remote: "origin" }))), "");
  assert.deepEqual([rows.local.length, rows.remote.length, rows.more], [90, 10, 20]);
});

test("a name Git refuses is refused while it is typed", () => {
  for (const name of ["a b", "a..b", "-a", "a/", "a.lock", "a~1", "a//b", "/a", ".a", "@", "a@{b"]) assert.equal(branchNameProblem(name, all), "Git does not take this name.", name);
  assert.equal(branchNameProblem("topic", all), "This branch exists already.");
  for (const name of ["", "fix/menu", "añb", "v1.2"]) assert.equal(branchNameProblem(name, all), undefined, name);
});

test("a refusal is shown without its kind", () => {
  assert.equal(plainRefusal("Conflict: a chat is working in this folder"), "A chat is working in this folder");
  assert.equal(plainRefusal("Something else: went wrong"), "Something else: went wrong");
  assert.equal(uncommitted({ ...all, dirty: true, changedFiles: 2, untrackedFiles: 1 }), 3);
  assert.equal(uncommitted({ ...all, changedFiles: 2 }), 0, "Git did not answer in time");
});

const worktree = (more: object = {}) => ({ id: "w", workspace: "/w", checkout: { id: "w", name: "fix", managed: true, exists: true, ...more } }) as unknown as Recent;

test("only a worktree with nothing to lose goes in one click", () => {
  const safety = (told: object | undefined, more?: object) => worktreeSafety(worktree(more), told as never).kind;
  assert.equal(safety({ branch: "fix", unmergedCommits: 0, uncommittedFiles: 0 }), "safe");
  assert.equal(safety({ branch: "fix", unmergedCommits: 2, uncommittedFiles: 0 }), "unmerged");
  assert.equal(safety({ branch: "fix", unmergedCommits: 2, uncommittedFiles: 1 }), "dirty", "files come before commits");
  // Not told is never taken for clean.
  assert.equal(safety(undefined), "unknown");
  assert.equal(safety({ branch: "fix", unmergedCommits: 0 }), "unknown");
  assert.equal(safety({ branch: "fix", unmergedCommits: 0, uncommittedFiles: null }), "unknown");
  assert.equal(safety({ unmergedCommits: 0, uncommittedFiles: 0 }, { exists: false }), "missing");
  assert.equal(safety({ unmergedCommits: 0, uncommittedFiles: 0 }, { managed: false }), "foreign");
});

test("a worktree's folder is told from the project's", () => {
  assert.equal(relativePath("/home/me/app", "/home/me/app-fix"), "../app-fix");
  assert.equal(relativePath("/home/me/app", "/home/me/app/.pengby/fix"), ".pengby/fix");
  assert.equal(relativePath("/home/me/app", "/srv/fix"), "/srv/fix");
  assert.equal(relativePath("C:\\code\\app", "C:\\code\\fix"), "..\\fix");
});
