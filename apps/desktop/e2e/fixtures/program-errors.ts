import { expect, type Page } from "@playwright/test";

/** What a mistake in the window's own code reads like, wherever it lands. */
const mistake =
  /Cannot (?:read|set) propert|Cannot destructure|is not (?:a function|iterable|defined)|undefined is not|null is not|Stale read from <|(?:Type|Reference|Range)Error|Desktop view failed|Unexpected error/;

export interface ProgramErrors {
  /** Everything seen so far, each with where it was seen. */
  seen: string[];
  /** Fails with what was seen, if anything was. */
  none(): Promise<void>;
}

/**
 * Watches a window for mistakes in its own code: errors the page throws,
 * the ones it logs, and the ones an error banner or the fallback page shows,
 * however briefly. Failures it was told of (a refused request, say) are not
 * among them. Reloads are watched too.
 */
export async function watchProgramErrors(page: Page): Promise<ProgramErrors> {
  const seen: string[] = [];
  page.on("pageerror", (error) => seen.push("thrown: " + (error.stack ?? error.message)));
  page.on("console", (message) => {
    if (message.type() === "error" && mistake.test(message.text())) seen.push("logged: " + message.text());
  });
  await page.exposeFunction("programErrorShown", (text: string) => {
    if (mistake.test(text)) seen.push("shown: " + text);
  });
  const watch = () => {
    const known = new WeakMap<Element, string>();
    const look = () => {
      for (const element of document.querySelectorAll('[role="alert"], .error-banner, .fatal')) {
        const text = element.textContent ?? "";
        if (known.get(element) === text) continue;
        known.set(element, text);
        void (window as unknown as { programErrorShown(text: string): void }).programErrorShown(
          element.classList.contains("fatal") ? "Desktop view failed: " + text : text,
        );
      }
    };
    new MutationObserver(look).observe(document, { subtree: true, childList: true, characterData: true });
    look();
  };
  await page.addInitScript(watch);
  await page.evaluate(watch);
  return {
    seen,
    async none() {
      // What was logged or shown in this moment has a frame to arrive.
      if (!page.isClosed())
        await page
          .evaluate(() => new Promise((done) => requestAnimationFrame(() => setTimeout(done))))
          .catch(() => {});
      expect(seen).toEqual([]);
    },
  };
}
