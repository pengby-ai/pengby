import type { FigureTheme } from "./figure-theme";

/**
 * A drawing as a file. On the page its colours come from custom properties
 * and are worked out by the browser; other programs know neither, so each
 * element gets the plain values it is drawn with.
 */
const DRAWN = [
  "fill", "fill-opacity", "stroke", "stroke-opacity", "stroke-width", "stroke-dasharray", "stroke-linecap", "stroke-linejoin",
  "opacity", "font-family", "font-size", "font-weight", "font-style", "text-anchor", "dominant-baseline", "text-decoration-line", "rx", "ry",
] as const;
const DEFAULTS: Partial<Record<(typeof DRAWN)[number], string>> = {
  "fill-opacity": "1", "stroke-opacity": "1", "stroke-dasharray": "none", "stroke-linecap": "butt", "stroke-linejoin": "miter",
  opacity: "1", "font-style": "normal", "text-anchor": "start", "dominant-baseline": "auto", "text-decoration-line": "none", rx: "auto",
  ry: "auto",
};

/** `color(srgb 0.1 0.2 0.3)`, which few programs read, as `#1a334d`. */
export function plainColor(value: string) {
  const match = /^color\(srgb ([\d.e+-]+) ([\d.e+-]+) ([\d.e+-]+)(?: \/ ([\d.e+-]+))?\)$/.exec(value);
  if (!match) return value;
  const byte = (text: string) => Math.max(0, Math.min(255, Math.round(Number(text) * 255)));
  const [red, green, blue] = [match[1], match[2], match[3]].map(byte);
  return match[4] !== undefined && Number(match[4]) < 1
    ? `rgba(${red}, ${green}, ${blue}, ${Number(match[4])})`
    : `#${[red, green, blue].map((part) => part.toString(16).padStart(2, "0")).join("")}`;
}

export function exportedSvg(drawn: SVGSVGElement, size: { width: number; height: number }, theme: FigureTheme) {
  const copy = drawn.cloneNode(true) as SVGSVGElement;
  const from = [drawn, ...drawn.querySelectorAll<SVGElement>("*")];
  const to = [copy, ...copy.querySelectorAll<SVGElement>("*")];
  from.forEach((element, index) => {
    const style = getComputedStyle(element);
    const target = to[index];
    target.removeAttribute("style");
    target.removeAttribute("class");
    for (const name of DRAWN) {
      const value = style.getPropertyValue(name);
      if (!value || value === DEFAULTS[name]) target.removeAttribute(name);
      // A gradient or pattern of its own keeps its reference.
      else if (/url\(/.test(element.getAttribute(name) ?? "")) continue;
      else target.setAttribute(name, name === "fill" || name === "stroke" ? plainColor(value) : value);
    }
  });
  const margin = 24;
  const box = drawn.viewBox.baseVal;
  const [x, y, width, height] = box?.width ? [box.x, box.y, box.width, box.height] : [0, 0, size.width, size.height];
  copy.setAttribute("xmlns", "http://www.w3.org/2000/svg");
  copy.setAttribute("viewBox", `${x - margin} ${y - margin} ${width + margin * 2} ${height + margin * 2}`);
  copy.setAttribute("width", String(Math.ceil(width + margin * 2)));
  copy.setAttribute("height", String(Math.ceil(height + margin * 2)));
  const ground = document.createElementNS("http://www.w3.org/2000/svg", "rect");
  for (const [name, value] of Object.entries({
    x: x - margin, y: y - margin, width: width + margin * 2, height: height + margin * 2, fill: theme.surface,
  }))
    ground.setAttribute(name, String(value));
  copy.prepend(ground);
  return {
    text: new XMLSerializer().serializeToString(copy),
    width: Math.ceil(width + margin * 2),
    height: Math.ceil(height + margin * 2),
  };
}

/** The drawing as a PNG, twice its size on the page, or less for one too large for a picture. */
export async function exportedPng(svg: { text: string; width: number; height: number }) {
  const image = new Image();
  image.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg.text)}`;
  await image.decode();
  const scale = Math.min(2, 8192 / svg.width, 8192 / svg.height);
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(svg.width * scale);
  canvas.height = Math.round(svg.height * scale);
  canvas.getContext("2d")!.drawImage(image, 0, 0, canvas.width, canvas.height);
  const blob = await new Promise<Blob | null>((done) => canvas.toBlob(done, "image/png"));
  if (!blob) throw new Error("The picture could not be made.");
  return new Uint8Array(await blob.arrayBuffer());
}
