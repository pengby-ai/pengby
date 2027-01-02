import test from "node:test";
import assert from "node:assert/strict";
import { createCleanedBlocks } from "../src/renderer/cleaned-blocks";

/** A block's content, as far as the store looks at it. */
class Block {
  constructor(public parts: string[]) {}
  cloneNode() {
    return new Block([...this.parts]);
  }
  querySelector(tag: string) {
    return this.parts.includes(tag) ? this : null;
  }
}

test("each drawing gets a cleaned block of its own, as the cleaning left it", () => {
  const cleaned = createCleanedBlocks<Block>();
  const first = new Block(["p"]);
  cleaned.keep("<p>", first);
  // What the app adds to the block on screen stays out of the one kept.
  first.parts.push("copy button");
  const second = cleaned.copy("<p>")!;
  assert.deepEqual(second.parts, ["p"]);
  second.parts.push("copy button");
  assert.deepEqual(cleaned.copy("<p>")!.parts, ["p"]);
  assert.equal(cleaned.copy("<p>other"), undefined);
});

test("a block with an image is cleaned every time", () => {
  const cleaned = createCleanedBlocks<Block>();
  cleaned.keep("<img>", new Block(["p", "img"]));
  assert.equal(cleaned.copy("<img>"), undefined);
  assert.deepEqual(cleaned.kept, { blocks: [], size: 0 });
});

test("the blocks used longest ago go first, by number and by text", () => {
  const few = createCleanedBlocks<Block>(3, 1_000);
  for (const html of ["a", "b", "c"]) few.keep(html, new Block(["p"]));
  assert.ok(few.copy("a"));
  few.keep("d", new Block(["p"]));
  assert.deepEqual(few.kept, { blocks: ["c", "a", "d"], size: 3 });

  const short = createCleanedBlocks<Block>(100, 40);
  for (const letter of "abcdefghijkl") short.keep(letter.repeat(4), new Block(["p"]));
  assert.equal(short.kept.size, 40);
  assert.equal(short.kept.blocks[0], "cccc");
  // One too long to keep pushes out nothing, and one kept counts once.
  short.keep("z".repeat(5), new Block(["p"]));
  short.keep("llll", new Block(["p"]));
  assert.equal(short.kept.size, 40);
  assert.equal(short.kept.blocks.length, 10);
});
