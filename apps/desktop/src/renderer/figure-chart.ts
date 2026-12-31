import * as vega from "vega";
import { compile, type Config, type TopLevelSpec } from "vega-lite";
import { expressionInterpreter } from "vega-interpreter";
import { blend, type FigureTheme } from "./figure-theme";

/**
 * Charts, in a part of the app of its own that loads with the first one
 * (figure-draw.ts). The window runs no code made from text, so a chart's
 * expressions are interpreted, and nothing it names is fetched.
 */
type Json = Record<string, unknown>;

/** Every address is refused; a picture written into the chart itself is not one. */
const refuse = () => Promise.reject(new Error("A chart loads nothing from outside its own text."));
const loader = {
  load: refuse,
  http: refuse,
  file: refuse,
  sanitize: (uri: string) => (/^data:image\/(?!svg)/i.test(uri) ? Promise.resolve({ href: uri }) : refuse()),
} as unknown as vega.Loader;

const silent = {
  level: () => silent,
  error: () => silent,
  warn: () => silent,
  info: () => silent,
  debug: () => silent,
} as unknown as vega.LoggerInterface;

function chartConfig(theme: FigureTheme): Config {
  const { surface, text, muted, line, series } = theme;
  const ramp = [0.18, 0.4, 0.7, 1].map((amount) => blend(series[1], surface, amount));
  return {
    background: "transparent",
    padding: 2,
    font: theme.font,
    view: { stroke: null, continuousHeight: 230 },
    title: {
      color: text, fontSize: 13, fontWeight: 600, anchor: "start", offset: 14, subtitleColor: muted, subtitleFontSize: 11.5,
    },
    axis: {
      labelColor: muted, titleColor: muted, labelFontSize: 11, titleFontSize: 11, titleFontWeight: 500, titlePadding: 10,
      gridColor: line, domainColor: line, ticks: false, labelPadding: 7,
    },
    axisY: { domain: false },
    axisBand: { grid: false },
    legend: {
      labelColor: muted, titleColor: muted, labelFontSize: 11, titleFontSize: 11, titleFontWeight: 500, symbolType: "circle",
      symbolSize: 70,
    },
    header: { labelColor: muted, titleColor: muted, labelFontSize: 11, titleFontSize: 11 },
    range: {
      category: [...series],
      ordinal: ramp,
      ramp,
      heatmap: ramp,
      diverging: [series[1], blend(muted, surface, 0.35), series[0]],
    },
    scale: { bandPaddingInner: 0.32, bandPaddingOuter: 0.2 },
    mark: { color: series[0], tooltip: true },
    bar: { cornerRadiusEnd: 3 },
    line: { strokeWidth: 2, strokeCap: "round", strokeJoin: "round" },
    area: { fillOpacity: 0.28, line: { strokeWidth: 2 } },
    point: { filled: true, size: 64 },
    arc: { stroke: surface, strokeWidth: 2 },
    rule: { color: muted },
    text: { color: text, fontSize: 11 },
  } as Config;
}

const COMPOSED = ["hconcat", "vconcat", "concat", "repeat", "facet", "spec"];

function runtime(source: Json, width: number, theme: FigureTheme): vega.Runtime {
  const spec = { ...source };
  // Its own ground would leave the theme's text unreadable on it.
  delete spec.background;
  if (typeof spec.config === "object" && spec.config) {
    const { background: _, ...config } = spec.config as Json;
    spec.config = config;
  }
  if (/\/schema\/vega\//.test(String(spec.$schema ?? "")))
    return vega.parse(spec as vega.Spec, { background: "transparent" } as vega.Config, { ast: true });
  const encoding = (spec.encoding ?? {}) as Json;
  if (!COMPOSED.some((key) => key in spec) && !("row" in encoding) && !("column" in encoding)) {
    if (spec.width === undefined || spec.width === "container") {
      spec.width = width;
      spec.autosize ??= { type: "fit-x", contains: "padding" };
    }
    if (spec.height === "container") delete spec.height;
  }
  const compiled = compile(spec as unknown as TopLevelSpec, { config: chartConfig(theme), logger: silent });
  return vega.parse(compiled.spec, undefined, { ast: true });
}

const view = (source: Json, width: number, theme: FigureTheme, options: vega.ViewOptions) =>
  new vega.View(runtime(source, width, theme), { expr: expressionInterpreter, loader, logger: silent, ...options });

/** A chart as a picture. */
export async function drawChart(spec: Json, width: number, theme: FigureTheme) {
  const made = view(spec, width, theme, { renderer: "none" });
  try {
    const svg = await made.toSVG();
    const size = (name: string) => Number(new RegExp(`^<svg[^>]*\\s${name}="([\\d.]+)"`).exec(svg)?.[1] ?? 0);
    return { svg, width: size("width"), height: size("height") };
  } finally {
    made.finalize();
  }
}

/** What the pointer is over, as names and values. */
function tooltip(theme: { place: HTMLElement }) {
  let box: HTMLElement | undefined;
  const hide = () => {
    box?.remove();
    box = undefined;
  };
  const show = (_: unknown, event: MouseEvent, __: unknown, value: unknown) => {
    if (value === null || value === undefined || value === "") return hide();
    if (!box) {
      box = document.createElement("div");
      box.className = "chart-tooltip";
      box.setAttribute("role", "status");
      theme.place.append(box);
    }
    const rows =
      typeof value === "object" && !Array.isArray(value)
        ? Object.entries(value as Json)
            // A field that sets both a place and a colour comes twice, once under its title.
            .filter(([name, item], index, all) =>
              !/^(?:__|Symbol\()/.test(name) &&
              all.findLastIndex(([other, same]) => other.toLowerCase() === name.toLowerCase() && same === item) === index)
            .slice(0, 12)
        : [["", String(value)] as [string, unknown]];
    box.replaceChildren(
      ...rows.flatMap(([name, item]) => {
        const label = document.createElement("span");
        label.textContent = name;
        const text = document.createElement("b");
        text.textContent = typeof item === "object" ? JSON.stringify(item) : String(item);
        return name ? [label, text] : [text];
      }),
    );
    const { offsetWidth, offsetHeight } = box;
    const x = event.clientX + 14 + offsetWidth > innerWidth - 8 ? event.clientX - 14 - offsetWidth : event.clientX + 14;
    const y = Math.min(event.clientY + 14, innerHeight - offsetHeight - 8);
    box.style.transform = `translate(${Math.max(8, x)}px, ${Math.max(8, y)}px)`;
  };
  return { show, hide };
}

/** The same chart, live in `host`: values under the pointer, selections and its own controls. */
export async function liveChart(host: HTMLElement, spec: Json, width: number, theme: FigureTheme, place: HTMLElement) {
  const tip = tooltip({ place });
  const made = view(spec, width, theme, { renderer: "svg", container: host, hover: true, tooltip: tip.show });
  try {
    await made.runAsync();
  } catch (error) {
    made.finalize();
    throw error;
  }
  host.addEventListener("pointerleave", tip.hide);
  return () => {
    host.removeEventListener("pointerleave", tip.hide);
    tip.hide();
    made.finalize();
  };
}
