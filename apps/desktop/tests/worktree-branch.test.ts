import test from "node:test";
import assert from "node:assert/strict";
import { branchNote, lossWarning, offeredBranch, removalRequest } from "../src/renderer/worktree-branch";
import en from "../../../locales/en.json";

test("a worktree's branch is offered only when the server names one", () => {
  assert.equal(offeredBranch({ unmergedCommits: 0 }), null);
  assert.deepEqual(offeredBranch({ branch: "haarness/fix", unmergedCommits: 0 }), { name: "haarness/fix", unmerged: 0 });
  assert.deepEqual(offeredBranch({ branch: "haarness/fix", unmergedCommits: 3 }), { name: "haarness/fix", unmerged: 3 });
});

test("a branch goes with its worktree only when picked, and its own commits only when their loss is accepted", () => {
  const merged = { name: "a", unmerged: 0 };
  const unmerged = { name: "b", unmerged: 2 };
  assert.deepEqual(removalRequest(null), { confirm: true });
  assert.deepEqual(removalRequest(null, true), { confirm: true });
  assert.deepEqual(removalRequest(merged), { confirm: true, deleteBranch: true });
  // Nothing is lost, so nothing is forced: commits made since keep the branch.
  assert.deepEqual(removalRequest(merged, true), { confirm: true, deleteBranch: true });
  assert.deepEqual(removalRequest(unmerged), { confirm: true, deleteBranch: true });
  assert.deepEqual(removalRequest(unmerged, true), { confirm: true, deleteBranch: true, forceDeleteBranch: true });
});

test("the notes about a branch count its commits and are in the catalog", () => {
  const notes = [0, 1, 2].map((unmerged) => branchNote({ name: "a", unmerged }));
  const warnings = [1, 2].map((unmerged) => lossWarning({ name: "a", unmerged }));
  assert.equal(new Set([...notes, ...warnings].map(([key]) => key)).size, 5);
  for (const [key, values] of [...notes, ...warnings]) {
    assert.ok(key in en, key);
    assert.deepEqual([...key.matchAll(/\{(\w+)\}/g)].map((match) => match[1]).sort(), Object.keys(values).sort(), key);
  }
  assert.deepEqual(notes[2][1], { count: 2 });
});
