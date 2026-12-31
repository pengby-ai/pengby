import assert from "node:assert/strict";
import { chmod, mkdir, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { candidates, childEnvironment, desktopLink, findProgram, NotInstalled, readServer, startServer } from "../src/cli.ts";

const posix = { skip: process.platform === "win32" };
let root: string;
before(async () => (root = await realpath(await mkdtemp(join(tmpdir(), "pengby-cli-")))));
after(() => rm(root, { recursive: true, force: true }));

async function program(name: string, body: string): Promise<string> {
  const file = join(root, name, "pengby");
  await mkdir(join(root, name), { recursive: true });
  await writeFile(file, `#!/bin/sh\n${body}\n`);
  await chmod(file, 0o755);
  return file;
}

test("the program is found on the PATH, in its usual folders, or where the setting says", posix, async () => {
  const usual = await program(".local/bin", "true");
  const onPath = await program("bin", "true");
  assert.equal(await findProgram("", { PATH: join(root, "bin") }, root), onPath);
  assert.equal(await findProgram("", { PATH: "" }, root), usual);
  assert.equal(await findProgram("~/bin/pengby", {}, root), onPath);
  await assert.rejects(findProgram("/nowhere/pengby", { PATH: join(root, "bin") }, root), NotInstalled);
  // A relative folder on the PATH would mean one inside whatever project is open.
  assert.ok(!candidates({ PATH: ".:bin" }, root, "linux").some((file) => file.startsWith("bin") || file.startsWith(".")));
});

test("the server starts for the folder, without the editor's own environment", posix, async () => {
  const file = await program(
    "start",
    `printf '%s\\n' "$@" > '${root}/args'; cat > '${root}/stdin'; env > '${root}/env'\necho 'a notice'\necho '{"schemaVersion":1,"url":"http://127.0.0.1:4096","token":"t","workspace":"x","upgradePending":false}'\nsleep 30 &`,
  );
  process.env.ELECTRON_RUN_AS_NODE = "1";
  const folder = join(root, "a project; $(touch pwned)");
  await mkdir(folder);
  const started = Date.now();
  try {
    assert.deepEqual(await startServer(file, folder), { url: "http://127.0.0.1:4096", token: "t" });
  } finally {
    delete process.env.ELECTRON_RUN_AS_NODE;
  }
  assert.ok(Date.now() - started < 20_000, "the server left running does not hold the call");
  assert.equal(await readFile(join(root, "args"), "utf8"), `--workspace\n${folder}\ndesktop\n`);
  assert.deepEqual(JSON.parse(await readFile(join(root, "stdin"), "utf8")), { action: "connect" });
  assert.doesNotMatch(await readFile(join(root, "env"), "utf8"), /ELECTRON_RUN_AS_NODE/);
});

test("a server that does not start says why", posix, async () => {
  const fails = await program("fails", "echo 'Error: the database is newer than this version' >&2; exit 1");
  await assert.rejects(startServer(fails, root), { message: "the database is newer than this version" });
  const hangs = await program("hangs", "exec sleep 30");
  await assert.rejects(startServer(hangs, root, undefined, 300), /did not start within/);
});

test("an answer that is not a server on this computer is not used", () => {
  assert.throws(() => readServer("hello"), /Update it/);
  assert.throws(() => readServer('{"url":"http://example.com","token":"t"}'), /Update it/);
});

test("what the editor sets for itself stays with it", () => {
  const kept = childEnvironment({ PATH: "/bin", ELECTRON_RUN_AS_NODE: "1", VSCODE_PID: "1", NODE_OPTIONS: "--x", NODE_ENV: "test" });
  assert.deepEqual(kept, { PATH: "/bin", NODE_ENV: "test" });
});

test("a Desktop link names the folder and the chat", () => {
  const link = new URL(desktopLink("/Users/a/my project & more+", "0190-chat"));
  assert.equal(link.protocol, "pengby:");
  assert.equal(link.host, "open");
  assert.equal(link.searchParams.get("workspace"), "/Users/a/my project & more+");
  assert.equal(link.searchParams.get("session"), "0190-chat");
  assert.ok(!desktopLink("/a b").includes("+"));
});
