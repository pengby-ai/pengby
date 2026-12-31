import type { DiagramReply, DiagramRequest } from "./figure.worker";
import { FIGURE_LIMITS, readChart, type ChartProblem, type FigureKind } from "./figures";
import { diagramColors, type FigureTheme } from "./figure-theme";

/**
 * Drawings of diagrams and charts, made once for a source, a width and a
 * theme and kept, so a reply that scrolls back into view has its full height
 * from its first frame. The libraries load with the first drawing.
 */
export type Drawing = { svg: string; width: number; height: number };
export type FigureProblem = { problem: ChartProblem | "long" | "failed"; detail?: string };
export type Drawn = Drawing | FigureProblem;
export const isDrawing = (value: Drawn): value is Drawing => "svg" in value;

const kept = new Map<string, Drawn>();
let size = 0;
const KEPT_BYTES = 12 * 1024 * 1024;
const cost = (key: string, value: Drawn) => (key.length + ("svg" in value ? value.svg.length : 0)) * 2;

/** Chart widths move in steps, so dragging a panel's edge does not redraw one at every pixel. */
export const chartWidth = (room: number) => Math.max(280, Math.min(640, Math.floor(room / 20) * 20));
const keyOf = (kind: FigureKind, source: string, width: number, theme: FigureTheme) =>
  `${kind}\n${kind === "chart" ? width : ""}\n${theme.key}\n${source}`;

function keep(key: string, value: Drawn) {
  kept.set(key, value);
  size += cost(key, value);
  for (const [oldest, old] of kept) {
    if (size <= KEPT_BYTES || oldest === key) break;
    kept.delete(oldest);
    size -= cost(oldest, old);
  }
}

/** A drawing already made, or why there is none. */
export function drawnFigure(kind: FigureKind, source: string, width: number, theme: FigureTheme): Drawn | undefined {
  const key = keyOf(kind, source, width, theme);
  const value = kept.get(key);
  if (value) {
    kept.delete(key);
    kept.set(key, value);
  }
  return value;
}

const drawing = new Map<string, Promise<Drawn>>();

export function drawFigure(kind: FigureKind, source: string, width: number, theme: FigureTheme): Promise<Drawn> {
  const key = keyOf(kind, source, width, theme);
  const ready = kept.get(key);
  if (ready) return Promise.resolve(ready);
  let running = drawing.get(key);
  if (!running) {
    running = (
      source.length > FIGURE_LIMITS[kind]
        ? Promise.resolve<Drawn>({ problem: "long" })
        : kind === "diagram"
          ? drawDiagram(source, theme)
          : drawChart(source, width, theme)
    ).then((value) => {
      drawing.delete(key);
      // A library that did not load, or one stopped, may do better next time.
      if (isDrawing(value) || value.problem !== "failed") keep(key, value);
      return value;
    });
    drawing.set(key, running);
  }
  return running;
}

async function drawChart(source: string, width: number, theme: FigureTheme): Promise<Drawn> {
  const read = readChart(source);
  if ("problem" in read) return read;
  let charts: typeof import("./figure-chart");
  try {
    charts = await import("./figure-chart");
  } catch (error) {
    return { problem: "failed", detail: String(error) };
  }
  try {
    return await charts.drawChart(read.spec, width, theme);
  } catch (error) {
    return { problem: "syntax", detail: error instanceof Error ? error.message : undefined };
  }
}

// One diagram at a time: when one takes too long, it is the one to stop.
type Waiting = { request: DiagramRequest; done: (value: Drawn) => void };
const DIAGRAM_TIME = 20_000;
let worker: Worker | undefined;
let sequence = 0;
let running: Waiting | undefined;
let timer: ReturnType<typeof setTimeout> | undefined;
let idle: ReturnType<typeof setTimeout> | undefined;
const queue: Waiting[] = [];

function stop() {
  worker?.terminate();
  worker = undefined;
}

function finish(value: Drawn) {
  clearTimeout(timer);
  const ended = running;
  running = undefined;
  ended?.done(value);
  next();
}

function next() {
  clearTimeout(idle);
  if (running) return;
  running = queue.shift();
  if (!running) {
    idle = setTimeout(stop, 60_000);
    return;
  }
  const fail = (detail: string) => {
    stop();
    finish({ problem: "failed", detail });
  };
  try {
    if (!worker) {
      worker = new Worker(new URL("./figure.worker.ts", import.meta.url), { type: "module" });
      worker.onmessage = ({ data }: MessageEvent<DiagramReply>) => {
        if (data.id !== running?.request.id) return;
        const { id: _, ...value } = data;
        finish(value);
      };
      worker.onerror = (event) => {
        event.preventDefault();
        fail(event.message);
      };
    }
    timer = setTimeout(() => fail("timeout"), DIAGRAM_TIME);
    worker.postMessage(running.request);
  } catch (error) {
    fail(String(error));
  }
}

const drawDiagram = (source: string, theme: FigureTheme) =>
  new Promise<Drawn>((done) => {
    queue.push({ request: { id: ++sequence, source, font: theme.font, colors: diagramColors(theme) }, done });
    next();
  });
