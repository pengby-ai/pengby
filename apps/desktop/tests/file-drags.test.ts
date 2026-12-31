import test from "node:test";
import assert from "node:assert/strict";
import { takeLateFiles } from "../src/main/file-drags";

test("the drag module is macOS's alone, and an app without it goes on", () => {
  const warned: string[] = [];
  const warn = console.warn;
  console.warn = (line: string) => void warned.push(line);
  try {
    const never = () => assert.fail("nothing to load here");
    assert.equal(takeLateFiles("/x.node", { platform: "linux", load: never }), false);
    assert.equal(takeLateFiles("/x.node", { platform: "win32", load: never }), false);
    assert.deepEqual(warned, []);
    const asked: string[] = [];
    assert.equal(takeLateFiles("/x.node", { platform: "darwin", load: (path) => (asked.push(path), true) }), true);
    assert.deepEqual([asked, warned], [["/x.node"], []]);
    // Chromium has no such view any more, or the file is missing.
    assert.equal(takeLateFiles("/x.node", { platform: "darwin", load: () => false }), false);
    assert.equal(takeLateFiles("/missing.node", { platform: "darwin" }), false);
    assert.equal(warned.length, 2);
  } finally {
    console.warn = warn;
  }
});
