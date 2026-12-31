import assert from "node:assert/strict";
import { mkdir, mkdtemp, realpath, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { cacheFolders, findServer, isLocal, records } from "../src/discovery.ts";
import { FakeServer } from "./server.ts";

let root: string;
before(async () => {
  root = await realpath(await mkdtemp(join(tmpdir(), "pengby-vscode-")));
  await mkdir(join(root, "project"));
  await mkdir(join(root, "other"));
});
after(() => rm(root, { recursive: true, force: true }));

async function record(name: string, id: string, content: unknown): Promise<void> {
  const folder = join(root, ".cache", name, "workspaces", id);
  await mkdir(folder, { recursive: true });
  await writeFile(join(folder, "runtime.json"), typeof content === "string" ? content : JSON.stringify(content));
}

test("records are looked for where this user's Pengby keeps them", () => {
  assert.deepEqual(cacheFolders({}, "/home/a"), [join("/home/a", ".cache", "pengby"), join("/home/a", ".cache", "haarness")]);
  assert.equal(cacheFolders({ XDG_CACHE_HOME: "/cache" }, "/home/a")[0], join("/cache", "pengby"));
  assert.equal(cacheFolders({ XDG_CACHE_HOME: "relative" }, "/home/a")[0], join("/home/a", ".cache", "pengby"));
  assert.deepEqual(cacheFolders({ PENGBY_DATA_DIR: "/lab" }, "/home/a"), [join("/lab", "cache")]);
});

test("only an address on this computer is ever given a token", () => {
  for (const url of ["http://127.0.0.1:80", "http://localhost:9", "http://[::1]:9"]) assert.ok(isLocal(url), url);
  for (const url of ["http://127.0.0.1.example.com", "http://10.0.0.1", "https://example.com", "file:///x", "http://localhost.example", "x"])
    assert.ok(!isLocal(url), url);
});

test("the live server of the folder is found among stale and foreign records", async () => {
  await using server = await new FakeServer(join(root, "project")).start();
  await using other = await new FakeServer(join(root, "other")).start();
  const workspace = join(root, "project");
  await record("pengby", "live", { url: server.url, token: server.token, pid: process.pid, workspace });
  await record("pengby", "broken", "{ not json");
  await record("pengby", "remote", { url: "http://192.0.2.1:80", token: "t", pid: process.pid, workspace });
  await record("pengby", "gone", { url: "http://127.0.0.1:9", token: "t", pid: 2 ** 30, workspace });
  // Says it is this folder's, and is another's: the port was given out again.
  await record("haarness", "reused", { url: other.url, token: other.token, pid: process.pid, workspace });
  await record("haarness", "refused", { url: server.url + "/", token: "old", pid: process.pid, workspace });
  await record("pengby", "elsewhere", { url: other.url, token: other.token, pid: process.pid, workspace: join(root, "other") });

  const options = { env: {}, home: root };
  assert.equal((await records(workspace, options)).length, 3);
  const expected = { url: server.url, token: server.token };
  assert.deepEqual(await findServer(workspace, options), expected);
  await symlink(workspace, join(root, "link"));
  assert.deepEqual(await findServer(join(root, "link"), options), expected);
  assert.equal(await findServer(join(root, "nowhere"), options), undefined);
  assert.equal(await findServer(workspace, { env: {}, home: join(root, "nobody") }), undefined);
});
