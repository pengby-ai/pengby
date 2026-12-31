import { Show, createSignal, onCleanup, onMount } from "solid-js";
import { t } from "./i18n";
import { useApp } from "./state";
import { Button, Icon } from "./ui";
import { drawingElement, type OpenedFigure } from "./figure-view";
import { exportedPng, exportedSvg } from "./figure-export";
import { figureTheme } from "./figure-theme";
import { figureName } from "./figures";

/*
 * A diagram or chart on its own, over the window: dragged about, zoomed with
 * a pinch, the wheel and Cmd/Ctrl, the buttons or + - 0, its source copied,
 * or saved as a file. Esc, a click beside it or Close shuts it, and the
 * keyboard is back where it was.
 */
const [viewing, setViewing] = createSignal<OpenedFigure>();
export const openFigure = (figure: OpenedFigure) => setViewing(figure);

const MOST = 8;
const LEAST = 0.1;

export function FigureViewer() {
  const app = useApp();
  return (
    <Show when={viewing()} keyed>
      {(figure) => {
        let dialog!: HTMLDialogElement;
        let stage!: HTMLDivElement;
        let paper!: HTMLDivElement;
        const { width, height } = figure.drawing;
        const svg = drawingElement(figure.drawing.svg);
        svg?.setAttribute("width", String(width));
        svg?.setAttribute("height", String(height));
        svg?.style.setProperty("max-width", "none");
        const [view, setView] = createSignal({ x: 0, y: 0, scale: 1 });
        const [moving, setMoving] = createSignal(false);
        const [copied, setCopied] = createSignal(false);
        let fitted = true;
        const fit = () => {
          const room = stage.getBoundingClientRect();
          // Larger than it is only up to twice: a small diagram fills the room without growing coarse.
          const scale = Math.min(2, (room.width - 160) / width, (room.height - 232) / height);
          setView({ x: (room.width - width * scale) / 2, y: (room.height - height * scale) / 2, scale });
          fitted = true;
        };
        /** Zooms by `factor` about a point of the stage, its middle unless given. */
        const zoom = (factor: number, x?: number, y?: number) => {
          const room = stage.getBoundingClientRect();
          const at = { x: x ?? room.width / 2, y: y ?? room.height / 2 };
          setView((now) => {
            const scale = Math.max(LEAST, Math.min(MOST, now.scale * factor));
            const share = scale / now.scale;
            return { x: at.x - (at.x - now.x) * share, y: at.y - (at.y - now.y) * share, scale };
          });
          fitted = false;
        };
        const pan = (x: number, y: number) => {
          setView((now) => ({ ...now, x: now.x + x, y: now.y + y }));
          fitted = false;
        };
        const close = () => {
          if (viewing() !== figure) return;
          dialog.close();
          setViewing(undefined);
          if (figure.opener.isConnected) figure.opener.focus({ preventScroll: true });
        };
        const save = async (kind: "svg" | "png") => {
          const drawn = paper.querySelector("svg");
          if (!drawn) return;
          const file = exportedSvg(drawn, { width, height }, figureTheme());
          const name = `${figureName(figure.kind, figure.source)}.${kind}`;
          const saved =
            kind === "svg" ? await window.haarness.save(name, file.text) : await window.haarness.saveImage(name, await exportedPng(file));
          if (saved) app.notify(t("Saved"), "done");
        };
        let copying: ReturnType<typeof setTimeout> | undefined;
        const copy = () =>
          void navigator.clipboard.writeText(figure.source).then(() => {
            clearTimeout(copying);
            setCopied(true);
            copying = setTimeout(() => setCopied(false), 1600);
          });
        onCleanup(() => clearTimeout(copying));
        onMount(() => {
          dialog.showModal();
          if (svg) paper.append(svg);
          fit();
          const resized = new ResizeObserver(() => fitted && fit());
          resized.observe(stage);
          // Solid's own wheel listener is passive, and the page behind must not zoom.
          const wheel = (event: WheelEvent) => {
            event.preventDefault();
            const room = stage.getBoundingClientRect();
            if (event.ctrlKey || event.metaKey)
              zoom(Math.exp(-event.deltaY * (event.ctrlKey ? 0.01 : 0.002)), event.clientX - room.left, event.clientY - room.top);
            else pan(-event.deltaX, -event.deltaY);
          };
          stage.addEventListener("wheel", wheel, { passive: false });
          onCleanup(() => {
            resized.disconnect();
            stage.removeEventListener("wheel", wheel);
          });
        });
        let last: { x: number; y: number } | undefined;
        let dragged = false;
        const title = () => (figure.kind === "chart" ? t("Chart") : t("Diagram"));
        return (
          <dialog
            ref={dialog}
            class="figure-viewer"
            aria-label={title()}
            onCancel={(event) => {
              event.preventDefault();
              close();
            }}
            onKeyDown={(event) => {
              if (event.metaKey || event.ctrlKey || event.altKey) return;
              const step = 60;
              const keys: Record<string, () => void> = {
                "+": () => zoom(1.25),
                "=": () => zoom(1.25),
                "-": () => zoom(0.8),
                "0": fit,
                ArrowLeft: () => pan(step, 0),
                ArrowRight: () => pan(-step, 0),
                ArrowUp: () => pan(0, step),
                ArrowDown: () => pan(0, -step),
              };
              const act = keys[event.key];
              if (!act) return;
              event.preventDefault();
              act();
            }}
          >
            <div
              ref={stage}
              class="figure-viewer-stage"
              classList={{ moving: moving() }}
              onPointerDown={(event) => {
                if (event.button !== 0) return;
                last = { x: event.clientX, y: event.clientY };
                dragged = false;
                stage.setPointerCapture(event.pointerId);
              }}
              onPointerMove={(event) => {
                if (!last) return;
                const x = event.clientX - last.x;
                const y = event.clientY - last.y;
                if (!dragged && Math.hypot(x, y) < 4) return;
                dragged = true;
                setMoving(true);
                last = { x: event.clientX, y: event.clientY };
                pan(x, y);
              }}
              onPointerUp={(event) => {
                const pressed = last;
                last = undefined;
                setMoving(false);
                if (!pressed || dragged) return;
                const box = paper.getBoundingClientRect();
                const inside =
                  event.clientX >= box.left && event.clientX <= box.right && event.clientY >= box.top && event.clientY <= box.bottom;
                if (!inside) close();
              }}
              onPointerCancel={() => {
                last = undefined;
                setMoving(false);
              }}
              onDblClick={(event) => {
                const room = stage.getBoundingClientRect();
                if (fitted) zoom(2, event.clientX - room.left, event.clientY - room.top);
                else fit();
              }}
            >
              <div
                ref={paper}
                class="figure-viewer-paper"
                style={{
                  width: `${width}px`,
                  height: `${height}px`,
                  transform: `translate(${view().x}px, ${view().y}px) scale(${view().scale})`,
                }}
              />
            </div>
            <div class="figure-viewer-bar" role="toolbar" aria-label={title()}>
              <Button icon="minus" size="sm" label={t("Zoom out")} onClick={() => zoom(0.8)} />
              <button type="button" class="figure-viewer-scale" title={t("Fit to window")} aria-label={t("Fit to window")} onClick={fit}>
                {Math.round(view().scale * 100)}%
              </button>
              <Button icon="plus" size="sm" label={t("Zoom in")} onClick={() => zoom(1.25)} />
              <i aria-hidden="true" />
              <button type="button" onClick={copy}>
                <Icon name={copied() ? "check" : "copy"} size="sm" />
                {copied() ? t("Copied") : t("Copy source")}
              </button>
              <button type="button" title={t("Save as {format}", { format: "SVG" })} onClick={() => void save("svg").catch(app.showError)}>
                <Icon name="download" size="sm" />
                SVG
              </button>
              <button type="button" title={t("Save as {format}", { format: "PNG" })} onClick={() => void save("png").catch(app.showError)}>
                <Icon name="download" size="sm" />
                PNG
              </button>
            </div>
            <Button class="image-viewer-close" icon="close" label={t("Close")} onClick={close} />
          </dialog>
        );
      }}
    </Show>
  );
}
