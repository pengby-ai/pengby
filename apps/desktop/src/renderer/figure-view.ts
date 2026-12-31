import DOMPurify from "dompurify";
import { runWithOwner, type Owner } from "solid-js";
import { insert } from "solid-js/web";
import { chartWidth, drawFigure, drawnFigure, isDrawing, type Drawn, type Drawing, type FigureProblem } from "./figure-draw";
import { figureTheme, type FigureTheme } from "./figure-theme";
import { chartHasControls, figureLanguage, readChart, type FigureKind } from "./figures";
import { copiedCode, shownCode } from "./markdown-dom";
import { markMade } from "./remote-images";
import type { JSX } from "solid-js";

/**
 * Diagrams and charts where a reply wrote them. The code block stays as it
 * is, with its text, and the drawing goes into it beside the code, one of the
 * two shown (`data-figure` on the block says which):
 *
 *   writing  its fence is still open: the code, kept short and calm
 *   drawing  the code, until the drawing is ready
 *   shown    the drawing
 *   source   the code, because the reader asked for it
 *   failed   the code, with a line saying why there is no drawing
 */

// Diagrams come as SVG text. The library refuses scripts and page styles by
// itself; this holds even if it one day does not. An instance of its own, so
// Markdown's rules and these never mix.
const drawings = DOMPurify(window);
export function drawingElement(svg: string): SVGSVGElement | undefined {
  const fragment = drawings.sanitize(svg, {
    USE_PROFILES: { svg: true, svgFilters: true },
    FORBID_TAGS: ["style", "image", "foreignObject"],
    RETURN_DOM_FRAGMENT: true,
  });
  return fragment.querySelector("svg") ?? undefined;
}

export interface FigureLabels {
  figure: (kind: FigureKind) => string;
  source: (kind: FigureKind, shown: boolean) => string;
  expand: string;
  problem: (kind: FigureKind, problem: FigureProblem["problem"]) => string;
}

export interface OpenedFigure {
  kind: FigureKind;
  source: string;
  drawing: Drawing;
  opener: HTMLElement;
}

interface Place {
  kind: FigureKind;
  source: string;
  look: string;
  holder?: HTMLElement;
  drawing?: Drawing;
  /** Ends a live chart. */
  stop?: () => void;
}

/** Blocks the reader wants to see as code, by their source: one drawn again comes back as it was left. */
const asSource = new Set<string>();
/** The reading column's width when last seen, for a reply drawn before it is laid out. */
let lastRoom = 640;
/** The tallest a drawing stands in a reply; the viewer shows it whole. */
const TALLEST = 520;
/** A drawing never shrinks past this share of its size in a reply; a wider one scrolls sideways. */
const SMALLEST = 0.55;

/** Sizes a drawing for the reply: its own size, narrower to fit, never so small its words are lost. */
function fit(svg: SVGSVGElement, { width, height }: Drawing) {
  if (!width || !height) return;
  const scale = Math.min(1, TALLEST / height);
  const natural = Math.round(width * scale);
  svg.setAttribute("width", String(natural));
  svg.removeAttribute("height");
  svg.style.maxWidth = "100%";
  svg.style.minWidth = `${Math.round(Math.min(natural, width * SMALLEST))}px`;
  svg.style.height = "auto";
  if (!svg.hasAttribute("viewBox")) svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
}

export function watchFigures(
  host: HTMLElement,
  options: {
    owner: Owner | null;
    labels: () => FigureLabels;
    icon: (name: "code" | "expand") => JSX.Element;
    /** Makes a change that alters a block's height without moving what is being read. */
    steady: (element: HTMLElement, change: () => void) => void;
    open: (figure: OpenedFigure) => void;
  },
) {
  const places = new Map<HTMLElement, Place>();
  let disposed = false;

  function clear(block: HTMLElement) {
    const place = places.get(block);
    place?.stop?.();
    place?.holder?.remove();
    block.querySelector(":scope > .figure-note")?.remove();
    for (const button of block.querySelectorAll(":scope > .code-tools > .figure-tool")) button.remove();
    delete block.dataset.figure;
    places.delete(block);
  }

  function tools(block: HTMLElement, place: Place) {
    const bar = block.querySelector<HTMLElement>(":scope > .code-tools");
    if (!bar) return;
    const labels = options.labels();
    const shown = block.dataset.figure === "shown";
    const button = (name: string, icon: "code" | "expand") => {
      let made = bar.querySelector<HTMLButtonElement>(`:scope > .${name}`);
      if (!made) {
        made = document.createElement("button");
        made.type = "button";
        made.className = `figure-tool ${name}`;
        const target = made;
        runWithOwner(options.owner, () => insert(target, () => options.icon(icon)));
      }
      return made;
    };
    const say = (element: HTMLButtonElement, label: string) => {
      element.setAttribute("aria-label", label);
      element.title = label;
    };
    if (!place.drawing) {
      for (const old of bar.querySelectorAll(":scope > .figure-tool")) old.remove();
      return;
    }
    const source = button("figure-source", "code");
    say(source, labels.source(place.kind, !shown));
    source.setAttribute("aria-pressed", String(!shown));
    const expand = button("figure-expand", "expand");
    say(expand, labels.expand);
    expand.hidden = !shown;
    if (bar.firstChild !== source) bar.prepend(source, expand);
  }

  function live(block: HTMLElement, place: Place, room: number, theme: FigureTheme) {
    if (place.kind !== "chart" || !place.holder) return;
    const read = readChart(place.source);
    if (!("spec" in read)) return;
    const canvas = place.holder.firstElementChild as HTMLElement;
    let ended = false;
    let finish: (() => void) | undefined;
    const start = () => {
      canvas.removeEventListener("pointerover", start);
      // In a layer of its own until it is drawn, so nothing blinks or moves.
      const stage = document.createElement("div");
      stage.className = "figure-stage";
      stage.hidden = true;
      canvas.append(stage);
      void import("./figure-chart")
        .then((charts) => charts.liveChart(stage, read.spec, room, theme, block.closest<HTMLElement>("dialog") ?? document.body))
        .then(
          (stop) => {
            if (ended) return stop();
            finish = stop;
            for (const child of Array.from(canvas.children)) if (child !== stage) child.remove();
            stage.hidden = false;
          },
          // The picture stays; it only does not answer the pointer.
          () => stage.remove(),
        );
    };
    if (chartHasControls(read.spec)) start();
    else canvas.addEventListener("pointerover", start);
    place.stop = () => {
      ended = true;
      canvas.removeEventListener("pointerover", start);
      finish?.();
    };
  }

  function put(block: HTMLElement, place: Place, value: Drawn, fresh: boolean, room: number, theme: FigureTheme) {
    const change = () => {
      const labels = options.labels();
      place.stop?.();
      place.stop = undefined;
      place.holder?.remove();
      place.holder = undefined;
      block.querySelector(":scope > .figure-note")?.remove();
      const svg = isDrawing(value) ? drawingElement(value.svg) : undefined;
      if (!svg || !isDrawing(value)) {
        place.drawing = undefined;
        block.dataset.figure = "failed";
        const problem = isDrawing(value) ? "failed" : value.problem;
        const note = document.createElement("span");
        note.className = "figure-note";
        note.textContent = labels.problem(place.kind, problem);
        if (!isDrawing(value) && value.detail) note.title = value.detail;
        markMade(note);
        block.insertBefore(note, block.querySelector(":scope > .code-tools"));
        return tools(block, place);
      }
      fit(svg, value);
      const holder = document.createElement("div");
      holder.className = fresh ? "figure figure-new" : "figure";
      holder.dataset.kind = place.kind;
      holder.setAttribute("role", "group");
      holder.setAttribute("aria-label", labels.figure(place.kind));
      const canvas = document.createElement("div");
      canvas.className = "figure-canvas";
      canvas.append(svg);
      holder.append(canvas);
      markMade(holder);
      place.holder = holder;
      place.drawing = value;
      block.dataset.figure = asSource.has(place.source) ? "source" : "shown";
      block.insertBefore(holder, block.querySelector(":scope > .code-tools"));
      live(block, place, room, theme);
      tools(block, place);
    };
    if (fresh) options.steady(block, change);
    else change();
  }

  /** Draws the figures of the reply as it now is; `writing` while more of it may come. */
  function refresh(writing: boolean) {
    if (disposed) return;
    const theme = figureTheme();
    const seen = new Set<HTMLElement>();
    for (const block of host.querySelectorAll<HTMLElement>("pre")) {
      const code = copiedCode(block);
      const language = figureLanguage(/language-([\w-]+)/.exec(code?.className ?? "")?.[1]);
      if (!code || !language) continue;
      seen.add(block);
      if (language.writing && writing) {
        if (places.has(block)) clear(block);
        block.dataset.figure = "writing";
        continue;
      }
      const source = shownCode(code);
      const room = chartWidth(block.clientWidth ? (lastRoom = block.clientWidth - 34) : lastRoom);
      const known = places.get(block);
      if (known && known.source === source && known.kind === language.kind && known.look === theme.key) {
        tools(block, known);
        continue;
      }
      const place: Place = { kind: language.kind, source, look: theme.key };
      // The old drawing stays until the new one takes its place.
      if (known && known.source === source) Object.assign(place, { holder: known.holder, drawing: known.drawing, stop: known.stop });
      else if (known) clear(block);
      places.set(block, place);
      const ready = drawnFigure(place.kind, source, room, theme);
      if (ready) {
        put(block, place, ready, false, room, theme);
        continue;
      }
      if (!place.holder) block.dataset.figure = "drawing";
      void drawFigure(place.kind, source, room, theme).then((value) => {
        if (disposed || places.get(block) !== place || !block.isConnected) return;
        put(block, place, value, !place.holder, room, theme);
      });
    }
    for (const block of Array.from(places.keys())) if (!seen.has(block)) clear(block);
    for (const block of host.querySelectorAll<HTMLElement>("pre[data-figure]")) if (!seen.has(block)) clear(block);
  }

  /** Takes a click or key meant for a figure; whether it did. */
  function press(target: Element): boolean {
    const block = target.closest<HTMLElement>("pre");
    const place = block && host.contains(block) ? places.get(block) : undefined;
    if (!block || !place?.drawing) return false;
    if (target.closest(".figure-source")) {
      const source = block.dataset.figure === "shown";
      if (source) asSource.add(place.source);
      else asSource.delete(place.source);
      if (asSource.size > 200) asSource.delete(asSource.values().next().value!);
      block.dataset.figure = source ? "source" : "shown";
      tools(block, place);
      return true;
    }
    // A diagram opens like a picture does; a chart's own clicks are its own.
    const canvas = place.kind === "diagram" ? target.closest<HTMLElement>(".figure-canvas") : null;
    if (canvas && (target.closest("a") || getSelection()?.toString())) return false;
    const opener = target.closest<HTMLElement>(".figure-expand") ?? canvas;
    if (!opener) return false;
    options.open({ kind: place.kind, source: place.source, drawing: place.drawing, opener });
    return true;
  }

  return {
    refresh,
    press,
    dispose() {
      disposed = true;
      for (const place of places.values()) place.stop?.();
      places.clear();
    },
  };
}
