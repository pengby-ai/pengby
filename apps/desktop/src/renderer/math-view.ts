import { MATH_DISPLAY, MATH_INLINE } from "./markdown-math";
import { markMade } from "./remote-images";

type Setter = typeof import("./math-katex");
let setter: Setter | undefined;
let loading: Promise<void> | undefined;

/** Loads the formula setter; resolves whether or not it could. */
export function loadMath() {
  return (loading ??= import("./math-katex")
    .then(async (loaded) => {
      await loaded.ready();
      setter = loaded;
    })
    .catch(() => {
      loading = undefined;
    }));
}

/**
 * Draws the formulas markdown-math.ts found under `root`, each in place of
 * the `code` holding its TeX. Whether any still waits for the setter to load.
 * TeX it cannot set stays as code, said to be so to nobody: the reader sees
 * what was written.
 */
export function drawMath(root: ParentNode): boolean {
  const formulas = root.querySelectorAll<HTMLElement>(`code.${MATH_INLINE}, code.${MATH_DISPLAY}`);
  if (!formulas.length) return false;
  if (!setter) return true;
  for (const code of Array.from(formulas)) {
    const display = code.classList.contains(MATH_DISPLAY);
    const tex = code.textContent ?? "";
    const place = document.createElement("span");
    place.className = display ? "math math-display" : "math";
    try {
      setter.setFormula(place, tex, display);
    } catch {
      code.className = "math-source";
      continue;
    }
    markMade(place);
    code.replaceWith(place);
  }
  return false;
}
