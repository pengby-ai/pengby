import test from "node:test";
import assert from "node:assert/strict";
import { chmod, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { LocalServer } from "../dist/index.js";
import { setting } from "../dist/environment.js";

test("a local server that cannot start says why", async () => {
  const folder = await mkdtemp(path.join(tmpdir(), "haarness-sdk-start-"));
  try {
    const executable = path.join(folder, "haarness");
    await writeFile(executable, "#!/bin/sh\necho 'warming up' >&2\necho 'Error: a Pengby server already runs in this folder' >&2\nexit 1\n");
    await chmod(executable, 0o755);
    await assert.rejects(
      LocalServer.start({ executable, workspace: folder, startupTimeoutMs: 5000 }),
      { message: "Pengby failed to start: Error: a Pengby server already runs in this folder" },
    );
  } finally {
    await rm(folder, { recursive: true, force: true });
  }
});

test("a variable is read under its former name where its own is unset or empty", () => {
  const names = ["PENGBY_SETTING_TEST", "HAARNESS_SETTING_TEST"];
  const cases = [
    [undefined, undefined, undefined], [undefined, "/old", "/old"], ["/new", "/old", "/new"],
    ["", "/old", "/old"], ["", undefined, ""], [undefined, "", ""],
  ];
  try {
    for (const [current, former, expected] of cases) {
      for (const [index, value] of [current, former].entries()) {
        if (value === undefined) delete process.env[names[index]];
        else process.env[names[index]] = value;
      }
      assert.equal(setting("PENGBY_SETTING_TEST"), expected);
    }
  } finally {
    for (const name of names) delete process.env[name];
  }
});
