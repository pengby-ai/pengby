/** What this needs of a `DocumentFragment`. */
export interface Fragment {
  cloneNode(deep: boolean): unknown;
  querySelector(selector: string): unknown;
}

/**
 * Blocks of Markdown cleaned before, by the HTML they were cleaned from, so
 * that a chat opened again is drawn from them: the cleaning is most of what
 * drawing one costs. Each is as the sanitizer left it and is only ever copied;
 * what the app does to a block comes after. One with an image is not kept,
 * since what its source read is noted for that very element.
 *
 * At most `blocks` of them and `text` characters of HTML are kept, those used
 * last. None may take more than a tenth of that by itself.
 */
export function createCleanedBlocks<F extends Fragment>(blocks = 600, text = 3_000_000) {
  const kept = new Map<string, F>();
  let size = 0;
  return {
    /** A copy of its own of the block cleaned from this HTML. */
    copy(html: string) {
      const known = kept.get(html);
      if (!known) return undefined;
      kept.delete(html);
      kept.set(html, known);
      return known.cloneNode(true) as F;
    },
    /** Keeps a copy of a block just cleaned; the block stays its caller's. */
    keep(html: string, block: F) {
      if (kept.has(html) || html.length > text / 10 || block.querySelector("img")) return;
      kept.set(html, block.cloneNode(true) as F);
      size += html.length;
      for (const oldest of kept.keys()) {
        if (kept.size <= blocks && size <= text) break;
        kept.delete(oldest);
        size -= oldest.length;
      }
    },
    /** What is kept now, oldest first: for tests. */
    get kept() {
      return { blocks: [...kept.keys()], size };
    },
  };
}
