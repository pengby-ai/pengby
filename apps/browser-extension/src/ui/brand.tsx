/*
 * The Pengby mark (from `brand/`): the penguin chick's head with its face cut
 * out, over its shoulders and collar, on the app-icon tile.
 */

/** The mark on its tile, as on the toolbar button. */
export function Tile(props: { size: number; class?: string }) {
  return (
    <svg
      class={"brand-tile" + (props.class ? " " + props.class : "")}
      width={props.size}
      height={props.size}
      viewBox="0 0 64 64"
      aria-hidden="true"
    >
      <rect width="64" height="64" rx="15" fill="var(--tile, #151413)" />
      <rect x="0.75" y="0.75" width="62.5" height="62.5" rx="14.25" fill="none" stroke="#ffffff" stroke-opacity="0.14" stroke-width="1.5" />
      <g transform="translate(6.4 4.4) scale(0.8)" fill="#ffffff">
        <path
          fill-rule="evenodd"
          d="M18.2 43.2C14.7 39.4 13 34.2 13.2 28.4C13.5 17.6 21.4 10.6 32 10.6C42.6 10.6 50.5 17.6 50.8 28.4C51 34.2 49.3 39.4 45.8 43.2C39.6 46.4 24.4 46.4 18.2 43.2ZM32 25C30 20.6 23.6 19.6 19.8 23.4C16.2 27 16.6 34.2 20.4 38.4C23.6 41.8 27.8 43 32 43C36.2 43 40.4 41.8 43.6 38.4C47.4 34.2 47.8 27 44.2 23.4C40.4 19.6 34 20.6 32 25ZM22.1 30.6a2.7 2.7 0 1 0 5.4 0a2.7 2.7 0 1 0-5.4 0ZM36.5 30.6a2.7 2.7 0 1 0 5.4 0a2.7 2.7 0 1 0-5.4 0ZM28.1 33.4C28.9 31.6 30.5 30.9 32 30.9C33.5 30.9 35.1 31.6 35.9 33.4C36.2 34.1 35.7 35 34.8 35.5C33.9 36.1 32.9 36.4 32 36.4C31.1 36.4 30.1 36.1 29.2 35.5C28.3 35 27.8 34.1 28.1 33.4Z"
        />
        <path d="M14.4 48.2C21.8 52.6 42.2 52.6 49.6 48.2C51.4 50.8 52.4 54 52.6 56.6C52.7 57.6 51.8 58.4 50.7 58.4L45.8 58.4C44.8 53.6 40.4 51.2 32 51.2C23.6 51.2 19.2 53.6 18.2 58.4L13.3 58.4C12.2 58.4 11.3 57.6 11.4 56.6C11.6 54 12.6 50.8 14.4 48.2Z" />
        <path fill="#df7336" d="M16.8 43.2C23.6 47.4 40.4 47.4 47.2 43.2C48.4 42.4 49.7 43.4 49.5 44.8C49.3 45.9 48.6 46.8 47.6 47.4C40.2 51.9 23.8 51.9 16.4 47.4C15.4 46.8 14.7 45.9 14.5 44.8C14.3 43.4 15.6 42.4 16.8 43.2Z" />
      </g>
    </svg>
  );
}
