/*
 * Brand artwork: the Pengby mark, a penguin chick, and its wordmark, drawn as
 * in `brand/`. Both inherit `currentColor`, so a surface sets the colour by
 * setting its own; the collar can take another, for a mark that shows status.
 * Pengby Model Runner's mark is the same chick as a rocket: `RunnerMark` in one
 * colour, `PengbyRunner` in its own.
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

/** The runner's box (`RUNNER_BOX` in the brand script), cropped to its drawing. */
const RUNNER_BOX = "-1.5 8.2 67 67";

const RUNNER_HOOD =
  "M 18.2 43.2 C 14.7 39.4, 13.0 34.2, 13.2 28.4 C 13.5 17.8, 23.6 8.8, 32.0 8.8 C 40.4 8.8, 50.5 17.8, 50.8 28.4 C 51.0 34.2, 49.3 39.4, 45.8 43.2 C 39.6 46.4, 24.4 46.4, 18.2 43.2 Z";

const RUNNER_FINS =
  "M 15.9 50.2 C 9.8 53.0, 6.7 58.4, 6.7 64.7 C 6.7 66.1, 8.3 66.7, 9.2 65.6 C 12.4 61.8, 16.6 59.3, 22.8 58.2 C 19.4 56.1, 17.0 53.6, 15.9 50.2 Z M 48.1 50.2 C 54.2 53.0, 57.3 58.4, 57.3 64.7 C 57.3 66.1, 55.7 66.7, 54.8 65.6 C 51.6 61.8, 47.4 59.3, 41.2 58.2 C 44.6 56.1, 47.0 53.6, 48.1 50.2 Z";

const RUNNER_FLAME =
  "M 26.5 58.4 C 21.6 64.6, 27.2 69.4, 30.6 74.2 C 31.3 75.1, 32.7 75.1, 33.4 74.2 C 36.8 69.4, 42.4 64.6, 37.5 58.4 Z";

/** Pengby Model Runner's mark inheriting `currentColor`. */
export function RunnerMark(props: { class?: string; label?: string }) {
  const maskId = "runner-" + createUniqueId();
  return (
    <svg
      class={"brand-mark" + (props.class ? " " + props.class : "")}
      viewBox={RUNNER_BOX}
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
      <path d={RUNNER_HOOD} mask={`url(#${maskId})`} />
      <path d={COLLAR} />
      <path d={RUNNER_FINS} />
      <path d={RUNNER_FLAME} />
    </svg>
  );
}

/** Pengby Model Runner's mark in full colour (`runner-mark.svg` in the brand
 * kit), for where the product itself is shown. Its name is always beside it. */
export function PengbyRunner(props: { class?: string }) {
  const id = createUniqueId();
  const plumage = "plumage-" + id;
  const flame = "flame-" + id;
  return (
    <svg
      class={"brand-mark" + (props.class ? " " + props.class : "")}
      viewBox={RUNNER_BOX}
      fill="none"
      aria-hidden="true"
    >
      <defs>
        <linearGradient id={plumage} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stop-color="var(--plumage-top)" />
          <stop offset="1" stop-color="var(--plumage-bottom)" />
        </linearGradient>
        <linearGradient id={flame} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stop-color="#f59252" />
          <stop offset="1" stop-color="#df7336" />
        </linearGradient>
      </defs>
      <path
        d="M 26.1 61.8 C 22.2 66.6, 27.0 69.6, 30.6 74.2 C 31.3 75.1, 32.7 75.1, 33.4 74.2 C 37.0 69.6, 41.8 66.6, 37.9 61.8 Z"
        fill={`url(#${flame})`}
      />
      <path
        d="M 29.0 61.8 C 26.9 64.5, 29.4 66.4, 31.2 68.6 C 31.6 69.1, 32.4 69.1, 32.8 68.6 C 34.6 66.4, 37.1 64.5, 35.0 61.8 Z"
        fill="#ffd28a"
      />
      <path
        d="M 25.0 58.1 L 39.0 58.1 L 38.2 60.7 C 38.0 61.4, 37.4 61.8, 36.7 61.8 L 27.3 61.8 C 26.6 61.8, 26.0 61.4, 25.8 60.7 Z"
        fill="#5b6170"
      />
      <path
        d="M 17.2 49.2 C 10.4 51.9, 6.7 57.6, 6.7 64.7 C 6.7 66.1, 8.3 66.7, 9.2 65.6 C 12.6 61.6, 17.2 59.1, 23.5 58.1 C 20.1 55.8, 17.9 52.9, 17.2 49.2 Z M 46.8 49.2 C 53.6 51.9, 57.3 57.6, 57.3 64.7 C 57.3 66.1, 55.7 66.7, 54.8 65.6 C 51.4 61.6, 46.8 59.1, 40.5 58.1 C 43.9 55.8, 46.1 52.9, 46.8 49.2 Z"
        fill="#df7336"
      />
      <path
        d="M 18.5 42.6 C 14.8 38.9, 13.0 33.8, 13.2 28.4 C 13.5 17.8, 23.6 8.8, 32.0 8.8 C 40.4 8.8, 50.5 17.8, 50.8 28.4 C 51.0 33.8, 49.2 38.9, 45.5 42.6 C 47.9 47.2, 47.0 52.4, 42.4 57.2 C 41.8 57.8, 41.0 58.1, 40.1 58.1 L 23.9 58.1 C 23.0 58.1, 22.2 57.8, 21.6 57.2 C 17.0 52.4, 16.1 47.2, 18.5 42.6 Z"
        fill={`url(#${plumage})`}
      />
      <path
        d="M 21.2 46.0 C 26.6 49.0, 37.4 49.0, 42.8 46.0 C 43.4 51.4, 38.6 55.5, 32.0 55.5 C 25.4 55.5, 20.6 51.4, 21.2 46.0 Z"
        fill="#faf7f2"
      />
      <path d={HEART_MASK} fill="#faf7f2" />
      <ellipse cx="21" cy="35.6" rx="2.55" ry="1.55" fill="#f2a894" opacity="0.72" />
      <ellipse cx="43" cy="35.6" rx="2.55" ry="1.55" fill="#f2a894" opacity="0.72" />
      <circle cx="24.8" cy="30.6" r="2.65" fill="#18191d" />
      <circle cx="23.8" cy="29.5" r="0.92" fill="#fff" />
      <circle cx="39.2" cy="30.6" r="2.65" fill="#18191d" />
      <circle cx="38.2" cy="29.5" r="0.92" fill="#fff" />
      <path
        d="M 27.6 33.4 C 28.6 31.2, 30.4 30.4, 32.0 30.4 C 33.6 30.4, 35.4 31.2, 36.4 33.4 C 36.8 34.2, 36.2 35.2, 35.2 35.8 C 34.1 36.5, 33.0 36.8, 32.0 36.8 C 31.0 36.8, 29.9 36.5, 28.8 35.8 C 27.8 35.2, 27.2 34.2, 27.6 33.4 Z"
        fill="#e27636"
        stroke="#18191d"
        stroke-width="1.35"
        stroke-linejoin="round"
      />
      <path d="M 30.2 31.8 C 31.2 31.3, 32.8 31.3, 33.8 31.8" stroke="#f49a5e" stroke-width="0.95" stroke-linecap="round" opacity="0.8" />
      <path d={COLLAR} fill="#df7336" />
      <path d="M 18.4 44.7 C 24.8 48.5, 39.2 48.5, 45.6 44.7" stroke="#f29861" stroke-width="0.95" stroke-linecap="round" opacity="0.5" />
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
      viewBox="0 0 359 96"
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
        x="96"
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
