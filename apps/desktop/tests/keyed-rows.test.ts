import test from "node:test";
import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { pathToFileURL } from "node:url";
import type { JSX } from "solid-js";

// Node is given Solid's server build, where nothing is ever drawn again. These
// tests are about what happens when values change, so they use the build the
// window runs.
const solid = pathToFileURL("node_modules/solid-js/dist/solid.js").href;
registerHooks({
  resolve: (specifier, context, next) =>
    specifier === "solid-js" ? { url: solid, shortCircuit: true } : next(specifier, context),
});
const { batch, createMemo, createRenderEffect, createRoot, createSignal, onCleanup } = await import("solid-js");
const { Kept, KeyedRows, lastKnown } = await import("../src/renderer/keyed-rows");

interface Row {
  key: string;
  location: { id: string };
}
const row = (key: string, id = key): Row => ({ key, location: { id } });

/** What a row draws: words that follow what they are read from. */
const words = (read: () => string) => createMemo(read) as unknown as JSX.Element;

/** Keeps `build`'s view drawn, and gives what is on screen at any moment. */
function draw(build: () => unknown) {
  let shown: unknown[] = [];
  const read = (value: unknown): unknown[] =>
    typeof value === "function" ? read(value()) : Array.isArray(value) ? value.flatMap(read) : value === undefined ? [] : [value];
  const dispose = createRoot((stop) => {
    const view = build();
    createRenderEffect(() => (shown = read(view)));
    return stop;
  });
  return { shown: () => shown, dispose };
}

test("the last value stays readable once there is none", () => {
  const [value, setValue] = createSignal<string | undefined>();
  let last!: () => string | undefined;
  const view = draw(() => (last = lastKnown(value)));
  assert.equal(last(), undefined);
  setValue("first");
  assert.equal(last(), "first");
  setValue(undefined);
  assert.equal(last(), "first");
  setValue("second");
  assert.equal(last(), "second");
  view.dispose();
});

test("a row removed from both lists at once is never drawn without its item", () => {
  const [rows, setRows] = createSignal([row("a"), row("b")]);
  const reads: (string | undefined)[] = [];
  const view = draw(() =>
    KeyedRows<Row>({
      get keys() {
        return rows().map((item) => item.key);
      },
      find: (key) => rows().find((item) => item.key === key),
      children: (item) => words(() => (reads.push(item()?.location.id), item().location.id)),
    }),
  );
  assert.deepEqual(view.shown(), ["a", "b"]);
  setRows([row("b", "b, renamed")]);
  assert.deepEqual(view.shown(), ["b, renamed"]);
  assert.ok(!reads.includes(undefined), "a drawn row saw no item");
  view.dispose();
});

test("an order kept apart from its items may name one that has gone or not come yet", () => {
  const [rows, setRows] = createSignal([row("a"), row("b")]);
  const [keys, setKeys] = createSignal(["a", "b", "c"]);
  const view = draw(() =>
    KeyedRows<Row>({
      get keys() {
        return keys();
      },
      find: (key) => rows().find((item) => item.key === key),
      children: (item) => words(() => item().location.id),
    }),
  );
  assert.deepEqual(view.shown(), ["a", "b"], "a key without an item draws nothing");
  setRows([row("b"), row("c")]);
  assert.deepEqual(view.shown(), ["a", "b", "c"], "the row whose item has gone waits for its key to go");
  setKeys(["c", "b"]);
  assert.deepEqual(view.shown(), ["c", "b"]);
  setKeys([]);
  assert.deepEqual(view.shown(), []);
  view.dispose();
});

test("an answer that comes after its row has gone still knows what it was about", async () => {
  const [rows, setRows] = createSignal([row("a", "this computer"), row("b")]);
  const archived: string[] = [];
  let answer!: () => void;
  const waiting = new Promise<void>((done) => (answer = done));
  let archive!: () => Promise<void>;
  const view = draw(() =>
    KeyedRows<Row>({
      get keys() {
        return rows().map((item) => item.key);
      },
      find: (key) => rows().find((item) => item.key === key),
      children: (item, key) => {
        // As a menu does: the props are read again once the server has answered.
        const props = {
          get connectionId() {
            return item().location.id;
          },
        };
        if (key === "a")
          archive = async () => {
            await waiting;
            archived.push(props.connectionId);
          };
        return key;
      },
    }),
  );
  const done = archive();
  setRows([row("b")]);
  assert.deepEqual(view.shown(), ["b"]);
  answer();
  await done;
  assert.deepEqual(archived, ["this computer"]);
  view.dispose();
});

test("a row read in the middle of a change set has its item", () => {
  const [rows, setRows] = createSignal([row("a"), row("b")]);
  let open!: () => string;
  const view = draw(() =>
    KeyedRows<Row>({
      get keys() {
        return rows().map((item) => item.key);
      },
      find: (key) => rows().find((item) => item.key === key),
      children: (item, key) => {
        const id = createMemo(() => item().location.id);
        if (key === "a") open = id;
        return words(id);
      },
    }),
  );
  batch(() => {
    setRows([row("b")]);
    assert.equal(open(), "a");
  });
  assert.deepEqual(view.shown(), ["b"]);
  view.dispose();
});

test("a row stays the same row while its item is replaced", () => {
  const [rows, setRows] = createSignal([row("a", "one"), row("b", "two")]);
  let drawn = 0;
  let gone = 0;
  const view = draw(() =>
    KeyedRows<Row>({
      get keys() {
        return rows().map((item) => item.key);
      },
      find: (key) => rows().find((item) => item.key === key),
      children: (item) => {
        drawn++;
        onCleanup(() => gone++);
        return words(() => item().location.id);
      },
    }),
  );
  setRows([row("b", "two again"), row("a", "one again")]);
  assert.deepEqual(view.shown(), ["two again", "one again"]);
  assert.deepEqual([drawn, gone], [2, 0]);
  setRows([row("a", "one again")]);
  assert.deepEqual([drawn, gone], [2, 1]);
  view.dispose();
});

test("what a kept view was given can still be read after it has left", async () => {
  const [connection, setConnection] = createSignal<{ id: string } | undefined>({ id: "studio" });
  let answer!: () => void;
  const waiting = new Promise<void>((done) => (answer = done));
  let ask!: () => Promise<string>;
  let drawn = 0;
  const view = draw(() =>
    Kept<{ id: string }>({
      get when() {
        return connection();
      },
      children: (item) => {
        drawn++;
        ask = async () => {
          await waiting;
          return item().id;
        };
        return words(() => item().id);
      },
    }),
  );
  assert.deepEqual(view.shown(), ["studio"]);
  setConnection({ id: "laptop" });
  assert.deepEqual(view.shown(), ["laptop"]);
  assert.equal(drawn, 1, "a newer value does not draw it afresh");
  const asked = ask();
  setConnection(undefined);
  assert.deepEqual(view.shown(), []);
  answer();
  assert.equal(await asked, "laptop");
  setConnection({ id: "back" });
  assert.deepEqual(view.shown(), ["back"]);
  assert.equal(drawn, 2);
  view.dispose();
});

test("only the absence of a value takes a kept view away", () => {
  const [value, setValue] = createSignal<string | null | undefined>("");
  const view = draw(() =>
    Kept<string | null>({
      get when() {
        return value();
      },
      children: (item) => words(() => `(${item()})`),
    }),
  );
  assert.deepEqual(view.shown(), ["()"]);
  setValue(null);
  assert.deepEqual(view.shown(), ["(null)"]);
  setValue(undefined);
  assert.deepEqual(view.shown(), []);
  view.dispose();
});
