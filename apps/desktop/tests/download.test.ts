import test from "node:test";
import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { ApiError } from "@haarness/sdk";
import { saveDownload } from "../src/main/download";

const large = () => Promise.reject(new ApiError(413, "http_error", "File exceeds 10 MiB", false, ""));
const tooLarge = () => new Error("too large");

async function folder(run: (root: string) => Promise<void>) {
  const root = await realpath(await mkdtemp(join(tmpdir(), "haarness-download-")));
  try {
    await run(root);
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}

test("a file is saved byte for byte, whether it came as text or not", () =>
  folder(async (root) => {
    const target = join(root, "saved");
    const save = (content: string, encoding: "utf8" | "base64") =>
      saveDownload({ name: "x", read: async () => ({ content, encoding }), choose: async () => target, tooLarge });
    assert.equal(await save("\ufeffpâté\r\n", "utf8"), true);
    assert.deepEqual(await readFile(target), Buffer.from("\ufeffpâté\r\n"));
    const bytes = Buffer.from([0, 255, 254, 10, 13, 128]);
    assert.equal(await save(bytes.toString("base64"), "base64"), true);
    assert.deepEqual(await readFile(target), bytes);
  }));

test("a cancelled save reads nothing, and a failed one leaves the chosen file alone", () =>
  folder(async (root) => {
    let reads = 0;
    const read = async () => ({ content: String(++reads), encoding: "utf8" as const });
    assert.equal(await saveDownload({ name: "x", read, choose: async () => undefined, tooLarge }), false);
    assert.equal(reads, 0);
    const target = join(root, "kept");
    await writeFile(target, "before");
    const gone = () => Promise.reject(new ApiError(404, "http_error", "This file no longer exists", false, ""));
    await assert.rejects(saveDownload({ name: "x", read: gone, choose: async () => target, tooLarge }), /no longer exists/);
    // Another computer's file is only as large as its server reads.
    await assert.rejects(saveDownload({ name: "x", read: large, choose: async () => target, tooLarge }), /too large/);
    assert.equal(await readFile(target, "utf8"), "before");
  }));

test("a large file of this computer is copied from disk, and only from its project", () =>
  folder(async (root) => {
    const project = join(root, "project");
    await mkdir(project);
    await writeFile(join(root, "secret"), "outside");
    await writeFile(join(project, "big.bin"), "big");
    await symlink(join(root, "secret"), join(project, "link"));
    const target = join(root, "copy");
    const save = (path: string, to = target) =>
      saveDownload({ name: path, read: large, local: { root: project, path }, choose: async () => to, tooLarge });
    assert.equal(await save("big.bin"), true);
    assert.equal(await readFile(target, "utf8"), "big");
    // Saved over itself, it stays whole.
    assert.equal(await save("big.bin", join(project, "big.bin")), true);
    assert.equal(await readFile(join(project, "big.bin"), "utf8"), "big");
    for (const path of ["../secret", "link"]) await assert.rejects(save(path), /escapes workspace/);
    assert.equal(await readFile(target, "utf8"), "big");
  }));
