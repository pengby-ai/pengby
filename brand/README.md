# Pengby brand assets

The marks Pengby ships: the penguin, the wordmark and the app icons, which files
to use where, and how the apps pick them up. It is for contributors working on
the apps, the website or release packaging.

```
svg/          the artwork: mark, wordmark, lockup, app icons, favicon, social card
png/          raster exports at the sizes the platforms ask for
icon.ico      Windows icon: 16, 32, 48, 128 and 256
favicon.ico   browser tabs: 16, 32 and 48
build_pengby_brand.py   draws all of the above
```

## The choices

| | |
|---|---|
| **Mark** | a baby emperor penguin, facing you, with a heart-shaped face |
| **Collar** | copper, and the one part that may take another colour, for a mark that shows status |
| **Colour** | slate and warm white with the copper collar; the mono files are one colour throughout |
| **Name** | capital initial, no period: **Pengby** |
| **Lockup** | the mark beside the name |
| **Model Runner** | the same penguin as a rocket: flippers for fins, a nozzle and a flame under the collar |

## Files

| File | Use |
|---|---|
| `svg/mark.svg` · `mark-light.svg` | the mark, for dark and light grounds |
| `svg/mark-mono.svg` | the mark in `currentColor` |
| `svg/wordmark.svg` · `-light` · `-mono` | the name alone |
| `svg/lockup.svg` · `-light` · `-mono` | the mark and the name |
| `svg/app-icon.svg` · `-light` · `-copper` | the icon's tile, padded as macOS expects |
| `svg/app-icon-ios.svg` · `-dark` · `-tinted` | iPhone and iPad, filling the square |
| `svg/favicon.svg` | tile tuned for 16px |
| `svg/runner-mark.svg` · `runner-mark-light.svg` | Pengby Model Runner's mark, for dark and light grounds |
| `svg/runner-mark-mono.svg` | that mark in `currentColor` |
| `svg/runner-app-icon.svg` | that mark on the app icon's tile |
| `svg/og-image.svg`, `png/og-image.png` | the card a shared link shows |
| `png/app-icon-*.png` | 16 to 1024 |
| `png/mark-512.png`, `png/lockup-1600.png`, `png/wordmark-1200.png` | raster exports |
| `png/runner-mark-512.png`, `png/runner-app-icon-512.png` | raster exports of Pengby Model Runner's |
| `icon.ico` | Windows; `assets/icon.ico` in the desktop app is a copy |
| `png/app-icon-1024.png` | also the source of Pengby for Chrome's toolbar icons |

## Pengby Model Runner

The runner's mark is the penguin lifting off. Its face, eyes, beak and collar are
the mark's own, in the same coordinates, so the two read as one family; only the
hood, the body and what is under it are drawn for it. It is taller than the mark
and has a box of its own, `RUNNER_BOX` in the script. In one colour the body is
the space between the collar, the fins and the flame, which keeps it clear at
16px. The name beside it is **Pengby Model Runner**, or **Model Runner** where
Pengby is already on the page.

## How the apps use them

`apps/desktop/src/renderer/brand.tsx` carries the one-colour mark and the lockup
as inline SVG so they inherit `currentColor` and scale off the font-size of
whatever they sit in. It also has the runner's mark twice: `RunnerMark` in one
colour, which `ProviderIcon.tsx` shows wherever the runner is a provider, and
`PengbyRunner` in full colour, for its card in Settings → Local models. It is the
only place brand artwork belongs; functional icons stay in `icons.tsx`. The app icon is `apps/desktop/assets/icon.png`, copied
from `png/app-icon-1024.png`; Linux packages take
`apps/desktop/assets/linux-icons/` (16 to 512 px, copies of `png/app-icon-*.png`).

Pengby for Chrome reads `png/app-icon-1024.png` at build time and writes its
16, 32, 48, 96 and 128 px icons from it (`apps/browser-extension/vite.config.ts`),
so a new app icon reaches the extension with its next build. Its pages draw the
mark from `apps/browser-extension/src/ui/brand.tsx`, and the page a browser shows
after sign-in from `crates/haarness-account/src/loopback.rs`.

The name is live text in the interface face at weight 600 rather than outlines,
because the system fonts it uses are not redistributable as outlines.

## Regenerating

The drawings are in the script. Change them there, then:

```sh
pip install resvg_py pillow
python3 brand/build_pengby_brand.py
```

It rewrites the files here (and draws a sheet of every one at the sizes it is
used at, to look over). Then copy the app icons to Desktop as listed above, and
bring `brand.tsx` along if a mark itself changed.
