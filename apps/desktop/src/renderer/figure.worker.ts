import type { Mermaid } from "mermaid";
import { repairDiagram } from "./figures";

/**
 * Lays out diagrams away from the window's own thread, so a large one never
 * holds up typing or scrolling, and one that never ends can be stopped
 * (figure-draw.ts). The library needs no page to draw on.
 */
export interface DiagramRequest {
  id: number;
  source: string;
  font: string;
  colors: Record<string, string | boolean>;
}
export type DiagramReply = { id: number } & (
  | { svg: string; width: number; height: number }
  | { problem: "syntax" | "failed"; detail?: string }
);

let library: Promise<Mermaid> | undefined;

self.onmessage = async ({ data }: MessageEvent<DiagramRequest>) => {
  const reply = (value: DiagramReply) => self.postMessage(value);
  let mermaid: Mermaid;
  try {
    mermaid = await (library ??= import("mermaid").then((loaded) => loaded.default));
  } catch (error) {
    library = undefined;
    return reply({ id: data.id, problem: "failed", detail: String(error) });
  }
  mermaid.initialize({
    startOnLoad: false,
    // Scripts, page styles and `javascript:` links in a diagram stay text.
    securityLevel: "strict",
    theme: "base",
    fontFamily: data.font,
    themeVariables: data.colors,
    // Close enough together that a graph of a few steps keeps its words readable in a reply.
    flowchart: { minNodeWidth: 44, wrappingWidth: 190, padding: 10, nodeSpacing: 34, rankSpacing: 38, diagramPadding: 4 },
  });
  let first: unknown;
  for (const source of [data.source, ...repairDiagram(data.source)]) {
    try {
      const { svg, width, height } = await mermaid.render(`figure-${data.id}`, source, {
        // The reading column's width: wide graphs are laid out closer together.
        availableWidth: 660,
      });
      return reply({ id: data.id, svg, width, height });
    } catch (error) {
      first ??= error;
    }
  }
  const { shortMessage, message } = first as { shortMessage?: string; message?: string };
  reply({ id: data.id, problem: "syntax", detail: shortMessage ?? message?.split("\n")[0] });
};
