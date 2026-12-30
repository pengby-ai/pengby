import test from "node:test";
import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import { Operations } from "../src/rpc";

// Chrome's host passes the driver's messages on as they are, so a name the
// model cannot call would reach it: tools are browser_files_get, not the
// method files.get behind it.
test("every tool the driver names to the model is spelled as the model calls it", async () => {
  const directory = new URL("../src/", import.meta.url);
  const methods = Operations.map((operation) => operation.name).sort((a, b) => b.length - a.length);
  const dotted = new RegExp(`\\bbrowser\\.(?:${methods.map((name) => name.replaceAll(".", "\\.")).join("|")})\\b`, "g");
  const tools = new Set(methods.map((name) => "browser_" + name.replaceAll(".", "_")));
  const wrong: string[] = [];
  for (const file of (await readdir(directory)).filter((name) => name.endsWith(".ts"))) {
    const source = await readFile(new URL(file, directory), "utf8");
    for (const match of source.matchAll(dotted)) wrong.push(`${file}: ${match[0]}`);
    for (const [name] of source.matchAll(/\bbrowser_[a-z_]+[a-z]\b/g)) if (!tools.has(name)) wrong.push(`${file}: ${name}`);
  }
  assert.deepEqual(wrong, []);
});
