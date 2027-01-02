/**
 * Saves of one file, one after another. A save asked for while another is
 * being written waits for it, and every further one asked for meanwhile is
 * that same waiting save: `save` takes what there is to write as it starts, so
 * the one write holds all of their changes. Opening a project notes half a
 * dozen things at once, and each wrote the whole file by itself before.
 */
export function createSaves(save: () => Promise<void>) {
  let last: Promise<void> = Promise.resolve();
  let waiting: Promise<void> | undefined;
  return {
    /** Settles once a write holding everything changed so far is done. */
    save() {
      waiting ??= last = last
        .catch(() => {})
        .then(() => {
          waiting = undefined;
          return save();
        });
      return waiting;
    },
    /** Settles once every save asked for so far has finished. */
    settled: () => last.catch(() => {}),
  };
}
