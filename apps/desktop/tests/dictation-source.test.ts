import test from "node:test";
import assert from "node:assert/strict";
import { chooseDictation, heardText, nativeDictation, webDictation, type Recognizer } from "../src/renderer/dictation-source";
import type { VoiceEvent } from "../src/shared";

class Fake implements Recognizer {
  static made: Fake[] = [];
  continuous = false;
  interimResults = false;
  lang = "";
  onstart: Recognizer["onstart"] = null;
  onend: Recognizer["onend"] = null;
  onerror: Recognizer["onerror"] = null;
  onresult: Recognizer["onresult"] = null;
  asked: string[] = [];
  constructor() {
    Fake.made.push(this);
  }
  start() {
    this.asked.push("start");
  }
  stop() {
    this.asked.push("stop");
  }
  abort() {
    this.asked.push("abort");
    this.onerror?.({ error: "aborted" });
    this.onend?.();
  }
  hear(...parts: [string, boolean][]) {
    this.onresult?.({ results: parts.map(([transcript, isFinal]) => Object.assign([{ transcript }], { isFinal })) });
  }
}
function listening(wait?: number) {
  const events: [string | undefined, VoiceEvent][] = [];
  const source = webDictation(() => new Fake(), wait);
  const unlisten = source.listen((id, event) => events.push([id, event]));
  return { events, source, unlisten };
}
const last = () => Fake.made.at(-1)!;

test("the browser engine's words are reported as one growing text", async () => {
  const { events, source, unlisten } = listening();
  await source.start("one", "de-DE");
  const engine = last();
  assert.deepEqual([engine.lang, engine.continuous, engine.interimResults], ["de-DE", true, true]);
  engine.onstart!();
  engine.hear(["guten", false]);
  engine.hear(["guten Tag", true], [" zusammen", false]);
  await source.stop("one");
  assert.deepEqual(engine.asked, ["start", "stop"]);
  // What is said until then still counts.
  engine.hear(["guten Tag", true], [" zusammen", true]);
  engine.onend!();
  assert.deepEqual(events, [
    ["one", { type: "started" }],
    ["one", { type: "transcript", text: "guten", isFinal: false }],
    ["one", { type: "transcript", text: "guten Tag zusammen", isFinal: false }],
    ["one", { type: "transcript", text: "guten Tag zusammen", isFinal: true }],
    ["one", { type: "ended" }],
  ]);
  unlisten();
  await source.start("two", "en-US");
  last().onstart!();
  assert.equal(events.length, 5);
});

test("a run begun elsewhere ends the one before, whose late words are dropped", async () => {
  const { events, source } = listening();
  await source.start("chat", "en-US");
  const first = last();
  await source.start("side", "en-US");
  assert.deepEqual(first.asked, ["start", "abort"]);
  first.hear(["late", true]);
  await source.stop("chat");
  assert.deepEqual(last().asked, ["start"]);
  await source.cancel("side");
  last().hear(["late", true]);
  assert.deepEqual(events, [["chat", { type: "ended" }], ["side", { type: "ended" }]]);
});

test("a refusal says why once, and an engine that never ends is given up", async (t) => {
  const { events, source } = listening(50);
  await source.start("one", "en-US");
  last().onerror!({ error: "network" });
  last().onend!();
  assert.deepEqual(events.splice(0), [
    ["one", { type: "error", message: "The speech recognition service can’t be reached from here." }],
    ["one", { type: "ended" }],
  ]);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  await source.start("two", "en-US");
  await source.stop("two");
  t.mock.timers.tick(50);
  assert.deepEqual(last().asked, ["start", "stop", "abort"]);
  assert.deepEqual(events, [["two", { type: "ended" }]]);
});

test("parts are joined with a space only where the language has them", () => {
  const parts = (...texts: string[]) => texts.map((transcript) => [{ transcript }]);
  assert.equal(heardText(parts("hello", "world")), "hello world");
  assert.equal(heardText(parts("Hello.", " There")), "Hello. There");
  assert.equal(heardText(parts("今日は", "晴れです")), "今日は晴れです");
  assert.equal(heardText([]), "");
});

test("macOS keeps its own dictation; elsewhere the engine's, or none at all", async () => {
  const asked: unknown[][] = [];
  const native = nativeDictation({
    voice: async (...args) => void asked.push(args),
    listen: () => () => {},
  });
  const engine = { webkitSpeechRecognition: Fake };
  assert.equal(chooseDictation("darwin", native, engine), native);
  assert.equal(chooseDictation("darwin", native, {}), native);
  assert.equal(chooseDictation("linux", native, {}), undefined);
  assert.equal(chooseDictation("", native, engine), undefined);
  const web = chooseDictation("win32", native, engine);
  assert.ok(web && web !== native);
  assert.equal(chooseDictation("win32", native, engine), web, "one microphone, one owner");
  await native.start("id", "en-US");
  await native.stop("id");
  await native.cancel("id");
  assert.deepEqual(asked, [["start", "id", "en-US"], ["stop", "id"], ["cancel", "id"]]);
});
