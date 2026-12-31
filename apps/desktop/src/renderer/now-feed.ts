import { createSignal } from "solid-js";
import type { NowView } from "../activity";

const [view, setView] = createSignal<NowView>({ waiting: [], working: [], finished: [] });
let following: (() => void) | undefined;

/** What needs the person, works and has finished in every connected project,
 * as the main process last said. Followed from the first read on. */
export function nowFeed() {
  if (!following) {
    following = window.haarness.onEvent((event) => {
      if (event.kind === "now") setView(event.data as NowView);
    });
    void window.haarness.now().then(setView).catch(() => {});
  }
  return view();
}
