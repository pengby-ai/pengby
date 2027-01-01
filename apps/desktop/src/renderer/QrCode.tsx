import { qrFrame, qrPath } from "./remote-control";

/**
 * A QR code from its rows of modules. It is black on white in every theme,
 * which phone cameras read most reliably, and carries its own light margin:
 * `quiet` modules on each side, four where nothing else keeps it clear.
 */
export function QrCode(props: { rows: string[]; label: string; quiet?: number; class?: string }) {
  const frame = () => qrFrame(props.rows, props.quiet);
  return (
    <svg
      class={props.class}
      viewBox={`${frame().start} ${frame().start} ${frame().side} ${frame().side}`}
      shape-rendering="crispEdges"
      role="img"
      aria-label={props.label}
    >
      <rect x={frame().start} y={frame().start} width={frame().side} height={frame().side} fill="#fff" />
      <path d={qrPath(props.rows)} fill="#000" />
    </svg>
  );
}
