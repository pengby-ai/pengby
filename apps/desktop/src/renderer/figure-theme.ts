import { createSignal } from "solid-js";

/** The colours a diagram or chart is drawn in: the window's own, as plain values. */
export interface FigureTheme {
  /** Changes with any colour here, so a drawing knows whether it is current. */
  key: string;
  dark: boolean;
  font: string;
  page: string;
  surface: string;
  raised: string;
  text: string;
  muted: string;
  accent: string;
  danger: string;
  green: string;
  /** Hairlines, solid: the palette's own are see-through. */
  line: string;
  /** Series colours, always taken in this order. */
  series: readonly string[];
}

/**
 * Six series, tangerine first. Each set was checked on its own ground for
 * lightness, contrast (3:1) and distance between neighbours, for readers with
 * and without colour blindness.
 */
export const FIGURE_SERIES = {
  dark: ["#e07a35", "#4d94e0", "#2fa572", "#a77be8", "#ba8f1c", "#e0629a"],
  light: ["#d2661f", "#2f74c8", "#1f8a5b", "#8455cf", "#a87a08", "#c74380"],
} as const;

const channels = (color: string) => {
  const hex = color.trim().replace("#", "");
  const full = hex.length <= 4 ? [...hex].map((digit) => digit + digit).join("") : hex;
  const at = (index: number) => parseInt(full.slice(index, index + 2), 16);
  return { rgb: [at(0), at(2), at(4)], alpha: full.length === 8 ? at(6) / 255 : 1 };
};

/** `amount` (0–1) of `color` over `ground`, counting the colour's own transparency. */
export function blend(color: string, ground: string, amount = 1) {
  const top = channels(color);
  const under = channels(ground).rgb;
  const share = top.alpha * amount;
  return (
    "#" +
    top.rgb
      .map((value, index) => Math.round(value * share + under[index] * (1 - share)).toString(16).padStart(2, "0"))
      .join("")
  );
}

const NAMES = ["page", "surface", "raised", "text", "muted", "accent", "danger", "green", "line"];

export function themeFrom(read: (name: string) => string, dark: boolean): FigureTheme {
  const [page, surface, raised, text, muted, accent, danger, green, line] = NAMES.map((name) => read(name).trim());
  const colors = { page, surface, raised, text, muted, accent, danger, green, line: blend(line, surface) };
  return {
    ...colors,
    key: `${dark ? "dark" : "light"} ${Object.values(colors).join(" ")}`,
    dark,
    font: '-apple-system, BlinkMacSystemFont, "Segoe UI", Inter, Roboto, "Helvetica Neue", Arial, sans-serif',
    series: FIGURE_SERIES[dark ? "dark" : "light"],
  };
}

const current = () => {
  const root = document.documentElement;
  const style = getComputedStyle(root);
  return themeFrom((name) => style.getPropertyValue("--" + name), root.dataset.theme !== "light");
};
/** What the colours follow from, as written on the page's root: unlike the
 * colours themselves it is read without working out the page's styles, and the
 * root's style also holds places that change as projects and panels do. */
const written = () => {
  const { dataset, style } = document.documentElement;
  return [dataset.theme, dataset.palette, ...NAMES.map((name) => style.getPropertyValue("--" + name))].join("\n");
};
const [theme, setTheme] = createSignal<FigureTheme>();
let watching = false;

/** The theme now; reading it in an effect follows a change of theme, palette or appearance. */
export function figureTheme(): FigureTheme {
  if (!watching) {
    watching = true;
    let read: string | undefined;
    const update = () => {
      const now = written();
      if (now === read) return;
      read = now;
      const next = current();
      if (next.key !== theme()?.key) setTheme(next);
    };
    update();
    new MutationObserver(update).observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["style", "data-theme", "data-palette"],
    });
  }
  return theme() ?? current();
}

/** A diagram's colours, from the window's. */
export function diagramColors(theme: FigureTheme): Record<string, string | boolean> {
  const { surface, raised, text, muted, accent, line } = theme;
  const edge = blend(muted, surface, 0.45);
  const soft = (color: string, amount = 0.2) => blend(color, surface, amount);
  const colors: Record<string, string | boolean> = {
    darkMode: theme.dark,
    background: surface,
    fontSize: "14px",
    primaryColor: raised,
    primaryTextColor: text,
    primaryBorderColor: edge,
    secondaryColor: soft(theme.series[1]),
    secondaryTextColor: text,
    tertiaryColor: soft(theme.series[2]),
    tertiaryTextColor: text,
    lineColor: blend(muted, surface, 0.8),
    textColor: text,
    titleColor: text,
    mainBkg: raised,
    nodeBorder: edge,
    nodeTextColor: text,
    clusterBkg: blend(raised, surface, 0.35),
    clusterBorder: line,
    edgeLabelBackground: surface,
    noteBkgColor: soft(accent, 0.16),
    noteBorderColor: soft(accent, 0.45),
    noteTextColor: text,
    actorBkg: raised,
    actorBorder: edge,
    actorTextColor: text,
    actorLineColor: line,
    signalColor: blend(muted, surface, 0.9),
    signalTextColor: text,
    labelBoxBkgColor: raised,
    labelBoxBorderColor: edge,
    labelTextColor: text,
    loopTextColor: text,
    activationBkgColor: soft(accent, 0.3),
    activationBorderColor: soft(accent, 0.6),
    gridColor: line,
    todayLineColor: accent,
    taskBkgColor: soft(theme.series[1], 0.45),
    taskBorderColor: soft(theme.series[1], 0.7),
    taskTextColor: text,
    taskTextDarkColor: text,
    taskTextLightColor: text,
    taskTextOutsideColor: text,
    activeTaskBkgColor: soft(accent, 0.5),
    activeTaskBorderColor: accent,
    doneTaskBkgColor: raised,
    doneTaskBorderColor: edge,
    critBkgColor: soft(theme.danger, 0.45),
    critBorderColor: theme.danger,
    sectionBkgColor: blend(raised, surface, 0.4),
    altSectionBkgColor: surface,
    sectionBkgColor2: blend(raised, surface, 0.4),
    pieStrokeColor: surface,
    pieOuterStrokeColor: surface,
    pieTitleTextColor: text,
    pieSectionTextColor: "#ffffff",
    pieLegendTextColor: text,
    pieOpacity: "1",
    errorBkgColor: soft(theme.danger),
    errorTextColor: text,
  };
  for (let index = 0; index < 12; index++) {
    const series = theme.series[index % theme.series.length];
    // Past the sixth, the same order again, lighter: the names beside them tell them apart.
    const tone = index < theme.series.length ? series : blend(series, surface, 0.6);
    colors[`pie${index + 1}`] = tone;
    colors[`cScale${index}`] = soft(series, index < theme.series.length ? 0.28 : 0.18);
    colors[`cScaleLabel${index}`] = text;
    if (index < 8) {
      colors[`git${index}`] = tone;
      colors[`gitBranchLabel${index}`] = "#ffffff";
    }
  }
  return colors;
}
