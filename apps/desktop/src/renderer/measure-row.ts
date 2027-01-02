import { batch, onCleanup } from "solid-js";

type Measure = (element: HTMLElement | null) => void;
/** Rows drawn but not measured yet, by the virtualizer that will. */
const drawn = new WeakMap<Measure, Set<HTMLElement>>();

/** Measures `element` once everything being drawn now is in the page. The rows
 * of one drawing are measured together and placed in one go: measured one by
 * one, each moved the others and had the whole list laid out again. */
export function measureRow(element: HTMLElement, measure: Measure) {
  let rows = drawn.get(measure);
  if (!rows) {
    drawn.set(measure, (rows = new Set()));
    queueMicrotask(() => {
      const rows = drawn.get(measure)!;
      drawn.delete(measure);
      batch(() => {
        for (const row of rows) if (row.isConnected) measure(row);
      });
    });
  }
  rows.add(element);
  // Solid disposes owners before detaching their DOM. Sweep measurements after
  // removal so virtualizers release both observers and cached row elements.
  onCleanup(() => queueMicrotask(() => measure(null)));
}

/**
 * The rows to draw for a view at the end of a list, before the view is there:
 * those that fill `view` from the last one up, by what is known of their sizes,
 * and `overscan` more.
 */
export function rowsAtEnd(
  { count, overscan }: { count: number; overscan: number },
  rows: ArrayLike<{ start: number; end: number }>,
  view: number,
) {
  let first = Math.max(0, count - 1);
  const top = (rows[first]?.end ?? 0) - view;
  while (first > 0 && rows[first].start > top) first--;
  first = Math.max(0, first - overscan);
  return Array.from({ length: count - first }, (_, index) => first + index);
}

/**
 * Whether the transcript's virtualizer moves the view when a row changes
 * size, so what is read stays in place. A row measured for the first time
 * that starts above the view does, as TanStack decides; a row measured again
 * does only when it lies wholly above the view (an image coming in above
 * what is read), now also while scrolling up, which TanStack's own rule
 * leaves out and so let the text jump. A row reaching into the view grows
 * below its top, where the reader is (a reply being written), so it does not.
 */
export function keepsRowsAbove<K>(
  item: { key: K; start: number; end: number },
  instance: { scrollOffset: number | null; scrollAdjustments: number; itemSizeCache: ReadonlyMap<K, number> },
) {
  const offset = (instance.scrollOffset ?? 0) + instance.scrollAdjustments;
  return instance.itemSizeCache.has(item.key) ? item.end <= offset : item.start < offset;
}
