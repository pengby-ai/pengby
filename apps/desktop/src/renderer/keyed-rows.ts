import { type Accessor, createMemo, type JSX, mapArray, untrack } from "solid-js";

/**
 * What `read` gives, or the last it gave once it gives nothing. For a value
 * something still under way was about: a chat being archived leaves its list
 * before the server has answered, and the answer is still about that chat.
 */
export function lastKnown<T>(read: () => T | undefined): Accessor<T | undefined> {
  return createMemo<T | undefined>((before) => {
    const now = read();
    return now === undefined ? before : now;
  });
}

/**
 * Draws its children while there is a value, as `Show` does, but what they
 * are given stays readable once the value is gone: it is then the last one.
 * For children that go on after a wait (a menu's action, a dialog's answer),
 * where `Show`'s own value throws.
 */
export function Kept<T>(props: { when: T | undefined; children: (item: Accessor<T>) => JSX.Element }): JSX.Element {
  const item = lastKnown(() => props.when);
  const here = createMemo(() => props.when !== undefined);
  return createMemo(() => (here() ? untrack(() => props.children(item as Accessor<T>)) : undefined)) as unknown as JSX.Element;
}

/**
 * A list drawn by key: a row stays the same row, with its focus and what it
 * has open, while its item is replaced by a newer copy.
 *
 * `find` looks a key's item up, and the list of keys and the items it looks
 * in need not change together (an order is kept apart from what it orders).
 * So a key without an item yet draws nothing until there is one, and a row
 * whose item is gone keeps the last one until its key goes too. A click, a
 * menu or an answer that comes after the row has left reads that same item:
 * what is drawn never sees `undefined`.
 */
export function KeyedRows<T>(props: {
  keys: readonly string[];
  find: (key: string) => T | undefined;
  children: (item: Accessor<T>, key: string) => JSX.Element;
}): JSX.Element {
  return createMemo(
    mapArray(
      () => props.keys,
      (key) => {
        const item = lastKnown(() => props.find(key));
        const known = createMemo(() => item() !== undefined);
        return createMemo(() => (known() ? untrack(() => props.children(item as Accessor<T>, key)) : undefined));
      },
    ),
  ) as unknown as JSX.Element;
}
