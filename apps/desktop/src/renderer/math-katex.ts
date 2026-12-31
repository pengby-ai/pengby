import katex from "katex";
import "katex/dist/katex.min.css";

/** The formula setter and its type, in a part of the app of its own that loads with the first formula. */
export async function ready() {
  // Set before its type arrives, a formula would be measured twice and jump.
  await Promise.all(
    ["1em KaTeX_Main", "italic 1em KaTeX_Math", "1em KaTeX_Size1", "1em KaTeX_Size2", "1em KaTeX_AMS"].map((face) =>
      document.fonts.load(face).catch(() => []),
    ),
  );
}

export function setFormula(place: HTMLElement, tex: string, display: boolean) {
  katex.render(tex, place, {
    displayMode: display,
    throwOnError: true,
    // No links, images or raw markup from a formula, and no endless macros.
    trust: false,
    strict: "ignore",
    maxExpand: 500,
    maxSize: 30,
  });
}
