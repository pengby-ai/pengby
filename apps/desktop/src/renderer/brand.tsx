/*
 * Brand artwork: the Pengby mark, a penguin chick, and its wordmark, drawn as
 * in `brand/`. Both inherit `currentColor`, so a surface sets the colour by
 * setting its own; the collar can take another, for a mark that shows status.
 *
 * Functional icons live in icons.tsx; this file is the brand, and nothing else
 * belongs in it.
 */
import { createUniqueId } from "solid-js";

const MONO_UPPER =
  "M 18.2 43.2 C 14.7 39.4, 13.0 34.2, 13.2 28.4 C 13.5 17.6, 21.4 10.6, 32.0 10.6 C 42.6 10.6, 50.5 17.6, 50.8 28.4 C 51.0 34.2, 49.3 39.4, 45.8 43.2 C 39.6 46.4, 24.4 46.4, 18.2 43.2 Z";

const HEART_MASK =
  "M 32.0 25.0 C 30.0 20.6, 23.6 19.6, 19.8 23.4 C 16.2 27.0, 16.6 34.2, 20.4 38.4 C 23.6 41.8, 27.8 43.0, 32.0 43.0 C 36.2 43.0, 40.4 41.8, 43.6 38.4 C 47.4 34.2, 47.8 27.0, 44.2 23.4 C 40.4 19.6, 34.0 20.6, 32.0 25.0 Z";

const BEAK =
  "M 28.1 33.4 C 28.9 31.6, 30.5 30.9, 32.0 30.9 C 33.5 30.9, 35.1 31.6, 35.9 33.4 C 36.2 34.1, 35.7 35.0, 34.8 35.5 C 33.9 36.1, 32.9 36.4, 32.0 36.4 C 31.1 36.4, 30.1 36.1, 29.2 35.5 C 28.3 35.0, 27.8 34.1, 28.1 33.4 Z";

const COLLAR =
  "M 16.8 43.2 C 23.6 47.4, 40.4 47.4, 47.2 43.2 C 48.4 42.4, 49.7 43.4, 49.5 44.8 C 49.3 45.9, 48.6 46.8, 47.6 47.4 C 40.2 51.9, 23.8 51.9, 16.4 47.4 C 15.4 46.8, 14.7 45.9, 14.5 44.8 C 14.3 43.4, 15.6 42.4, 16.8 43.2 Z";

const MONO_LOWER =
  "M 14.4 48.2 C 21.8 52.6, 42.2 52.6, 49.6 48.2 C 51.4 50.8, 52.4 54.0, 52.6 56.6 C 52.7 57.6, 51.8 58.4, 50.7 58.4 L 45.8 58.4 C 44.8 53.6, 40.4 51.2, 32.0 51.2 C 23.6 51.2, 19.2 53.6, 18.2 58.4 L 13.3 58.4 C 12.2 58.4, 11.3 57.6, 11.4 56.6 C 11.6 54.0, 12.6 50.8, 14.4 48.2 Z";

/** The square Pengby mark inheriting `currentColor`. Its box is cropped to the
 * drawing and centred on it, so it lines up with text beside it. */
export function Mark(props: { class?: string; collarColor?: string; label?: string }) {
  const maskId = "mark-" + createUniqueId();
  return (
    <svg
      class={"brand-mark" + (props.class ? " " + props.class : "")}
      viewBox="6 8.5 52 52"
      fill="currentColor"
      role={props.label ? "img" : undefined}
      aria-label={props.label}
      aria-hidden={props.label ? undefined : "true"}
    >
      <defs>
        <mask id={maskId}>
          <rect width="64" height="64" fill="#fff" />
          <path d={HEART_MASK} fill="#000" />
          <circle cx="24.8" cy="30.6" r="2.7" fill="#fff" />
          <circle cx="23.8" cy="29.5" r="0.85" fill="#000" />
          <circle cx="39.2" cy="30.6" r="2.7" fill="#fff" />
          <circle cx="38.2" cy="29.5" r="0.85" fill="#000" />
          <path d={BEAK} fill="#fff" stroke="#fff" stroke-width="1.0" stroke-linejoin="round" />
          <path d="M 29.6 33.4 C 30.7 34.3, 33.3 34.3, 34.4 33.4" stroke="#000" stroke-width="1.2" stroke-linecap="round" fill="none" />
        </mask>
      </defs>
      <path d={MONO_UPPER} mask={`url(#${maskId})`} />
      <path d={MONO_LOWER} />
      <path d={COLLAR} fill={props.collarColor ?? "currentColor"} />
    </svg>
  );
}

const STACK =
  '-apple-system, BlinkMacSystemFont, "SF Pro Display", "Segoe UI Variable Text", "Segoe UI", Inter, Roboto, "Helvetica Neue", Arial, sans-serif';

/** The mark beside the name, which is live text in the interface face: the
 * system fonts it uses are not redistributable as outlines. The box is 96 tall
 * around type set at 76, so the drawing scales off the element's own
 * font-size. The mark is centred on the capital's middle. */
export function Wordmark(props: { class?: string; accentCollar?: boolean }) {
  const maskId = "wordmark-" + createUniqueId();
  return (
    <svg
      class={"brand-wordmark" + (props.class ? " " + props.class : "")}
      viewBox="0 0 348 96"
      fill="currentColor"
      role="img"
      aria-label="Pengby"
    >
      <defs>
        <mask id={maskId}>
          <rect width="64" height="64" fill="#fff" />
          <path d={HEART_MASK} fill="#000" />
          <circle cx="24.8" cy="30.6" r="2.7" fill="#fff" />
          <circle cx="23.8" cy="29.5" r="0.85" fill="#000" />
          <circle cx="39.2" cy="30.6" r="2.7" fill="#fff" />
          <circle cx="38.2" cy="29.5" r="0.85" fill="#000" />
          <path d={BEAK} fill="#fff" stroke="#fff" stroke-width="1.0" stroke-linejoin="round" />
        </mask>
      </defs>
      <g transform="translate(-19.5 -17) scale(1.8)">
        <path d={MONO_UPPER} mask={`url(#${maskId})`} />
        <path d={MONO_LOWER} />
        <path d={COLLAR} fill={props.accentCollar ? "#DF7336" : "currentColor"} />
      </g>
      <text
        x="85"
        y="72"
        font-family={STACK}
        font-size="76"
        font-weight="600"
        letter-spacing="-2.4"
      >
        Pengby
      </text>
    </svg>
  );
}
