import test from "node:test";
import assert from "node:assert/strict";
import { memoryChoice, memoryChoices, memorySize, usual, type LanguageSettingsValue } from "../src/renderer/language-memory";

const settings = (globalMaxMemoryMb: number | null, inheritedMaxMemoryMb = 2048): LanguageSettingsValue => ({
  maxMemoryMb: globalMaxMemoryMb ?? inheritedMaxMemoryMb,
  globalMaxMemoryMb,
  inheritedMaxMemoryMb,
  source: globalMaxMemoryMb === null ? "default" : "global",
  sourceFile: null,
});

test("the memory limits offered hold the usual one once, a saved one in its place, and no limit last", () => {
  assert.deepEqual(memoryChoices(settings(null)), [1024, usual, 4096, 8192, 16384, 0]);
  assert.deepEqual(memoryChoices(settings(3072)), [1024, usual, 3072, 4096, 8192, 16384, 0]);
  assert.deepEqual(memoryChoices(settings(0)), [1024, usual, 4096, 8192, 16384, 0]);
  // A team's own default, or none at all, is what stands without a choice.
  assert.deepEqual(memoryChoices(settings(null, 600)), [usual, 1024, 2048, 4096, 8192, 16384, 0]);
  assert.deepEqual(memoryChoices(settings(null, 0)), [1024, 2048, 4096, 8192, 16384, usual]);
});

test("the choice shown is the saved limit, and always one of those offered", () => {
  assert.equal(memoryChoice(settings(null)), usual);
  assert.equal(memoryChoice(settings(2048)), usual);
  assert.equal(memoryChoice(settings(0)), 0);
  for (const value of [settings(null), settings(2048), settings(0), settings(700), settings(4096, 0)])
    assert.ok(memoryChoices(value).includes(memoryChoice(value)));
});

test("a limit reads in the language's own units", () => {
  assert.equal(memorySize(2048, "en"), "2 GB");
  assert.equal(memorySize(1536, "en"), "1.5 GB");
  assert.equal(memorySize(768, "en"), "768 MB");
  assert.match(memorySize(4096, "fr"), /^4\sGo$/);
});
