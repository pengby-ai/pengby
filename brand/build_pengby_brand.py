#!/usr/bin/env python3
"""
Single-source Pengby brand asset generator (Baby Emperor Penguin Chick).

Generates:
  - svg/: 17 master SVGs (dark, copper, light, iOS default/dark/tinted, mark, mono, favicon, wordmark, lockup, og-image)
  - svg/runner-*: Pengby Model Runner's mark (dark, light, mono) and its app icon
  - png/: 16..1024px icons, iOS 1024s, mark-512, wordmark-1200, lockup-1600, og-image (1200x630), runner-*-512
  - icon.ico (16, 32, 48, 128, 256) and favicon.ico (16, 32, 48)
  - android/: adaptive icon XML drawables + monochrome & notification vectors (66/108dp safe zone)
  - qa-contact-sheet.png, every drawing at the sizes it is used at

Needs `pip install resvg_py pillow`.
"""

from __future__ import annotations

import io
import math
from pathlib import Path

import resvg_py
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent
SVG_DIR = ROOT / "svg"
PNG_DIR = ROOT / "png"
ANDROID_DIR = ROOT / "android"
for d in (SVG_DIR, PNG_DIR, ANDROID_DIR):
    d.mkdir(parents=True, exist_ok=True)


def superellipse_path(cx: float, cy: float, rx: float, ry: float, n: float = 5.0, steps: int = 160) -> str:
    pts = []
    for i in range(steps):
        t = 2.0 * math.pi * i / steps
        ct, st = math.cos(t), math.sin(t)
        x = cx + rx * math.copysign(abs(ct) ** (2.0 / n), ct)
        y = cy + ry * math.copysign(abs(st) ** (2.0 / n), st)
        pts.append(f"{'M' if i == 0 else 'L'}{x:.3f} {y:.3f}")
    return "".join(pts) + "Z"


# Core 64x64 Pengby Baby Emperor Penguin Chick geometry
# Matches the irresistible heart-face mask, plump head, glossy eyes, rosy blush,
# cheerful beak, and separable curved copper collar from the approved Pengby sheet!

# Plump penguin head + shoulders outer silhouette (bleeds smoothly to bottom for app icons)
PENGUIN_ICON_OUTER_PATH = (
    "M 11.5 62.5 "
    "C 12.2 54.0, 14.5 47.2, 18.0 43.0 "
    "C 14.5 39.2, 12.8 34.0, 13.0 28.4 "
    "C 13.3 17.6, 21.4 10.6, 32.0 10.6 "
    "C 42.6 10.6, 50.7 17.6, 51.0 28.4 "
    "C 51.2 34.0, 49.5 39.2, 46.0 43.0 "
    "C 49.5 47.2, 51.8 54.0, 52.5 62.5 "
    "Z"
)

# Standalone mark outer silhouette (graceful rounded penguin shoulders/base at y=57.2)
PENGUIN_MARK_OUTER_PATH = (
    "M 14.0 54.8 "
    "C 14.5 49.4, 16.2 45.2, 18.5 42.6 "
    "C 14.8 38.9, 13.0 33.8, 13.2 28.4 "
    "C 13.5 17.6, 21.4 10.6, 32.0 10.6 "
    "C 42.6 10.6, 50.5 17.6, 50.8 28.4 "
    "C 51.0 33.8, 49.2 38.9, 45.5 42.6 "
    "C 47.8 45.2, 49.5 49.4, 50.0 54.8 "
    "C 50.2 56.4, 49.0 57.5, 47.4 57.5 "
    "L 16.6 57.5 "
    "C 15.0 57.5, 13.8 56.4, 14.0 54.8 Z"
)

# Iconic creamy-white heart-shaped baby emperor penguin face mask!
HEART_FACE_MASK_PATH = (
    "M 32.0 25.0 "
    # Left heart lobe curving smoothly up and around left eye & cheek
    "C 30.0 20.6, 23.6 19.6, 19.8 23.4 "
    "C 16.2 27.0, 16.6 34.2, 20.4 38.4 "
    "C 23.6 41.8, 27.8 43.0, 32.0 43.0 "
    # Right heart lobe mirror
    "C 36.2 43.0, 40.4 41.8, 43.6 38.4 "
    "C 47.4 34.2, 47.8 27.0, 44.2 23.4 "
    "C 40.4 19.6, 34.0 20.6, 32.0 25.0 Z"
)

# Soft snow-white rounded belly below the collar
BELLY_ICON_PATH = (
    "M 17.8 62.5 "
    "C 18.6 55.2, 21.8 49.4, 32.0 49.4 "
    "C 42.2 49.4, 45.4 55.2, 46.2 62.5 Z"
)

BELLY_MARK_PATH = (
    "M 19.2 57.5 "
    "C 19.8 52.6, 23.2 49.4, 32.0 49.4 "
    "C 40.8 49.4, 44.2 52.6, 44.8 57.5 Z"
)

# Cute cheerful curved penguin beak (two-part: warm orange-copper beak + crisp subtle smile outline below)
BEAK_PATH = (
    "M 27.6 33.4 "
    "C 28.6 31.2, 30.4 30.4, 32.0 30.4 "
    "C 33.6 30.4, 35.4 31.2, 36.4 33.4 "
    "C 36.8 34.2, 36.2 35.2, 35.2 35.8 "
    "C 34.1 36.5, 33.0 36.8, 32.0 36.8 "
    "C 31.0 36.8, 29.9 36.5, 28.8 35.8 "
    "C 27.8 35.2, 27.2 34.2, 27.6 33.4 Z"
)

BEAK_SMILE_UNDER = (
    "M 28.5 34.4 C 29.8 36.0, 34.2 36.0, 35.5 34.4"
)

# Separable burnished-copper collar band wrapping gracefully across the neck (iOS/Android status bar!)
COLLAR_PATH = (
    "M 16.8 43.2 "
    "C 23.6 47.4, 40.4 47.4, 47.2 43.2 "
    "C 48.4 42.4, 49.7 43.4, 49.5 44.8 "
    "C 49.3 45.9, 48.6 46.8, 47.6 47.4 "
    "C 40.2 51.9, 23.8 51.9, 16.4 47.4 "
    "C 15.4 46.8, 14.7 45.9, 14.5 44.8 "
    "C 14.3 43.4, 15.6 42.4, 16.8 43.2 Z"
)

# Monochrome outer penguin head+shoulders (for crisp 1-color `currentColor` mark, Android notif, iOS tinted)
# Uses evenodd / compound path with heart face mask cut out and cute eyes + beak left solid!
MONO_HEAD_SHOULDERS_UPPER = (
    "M 18.2 43.2 "
    "C 14.7 39.4, 13.0 34.2, 13.2 28.4 "
    "C 13.5 17.6, 21.4 10.6, 32.0 10.6 "
    "C 42.6 10.6, 50.5 17.6, 50.8 28.4 "
    "C 51.0 34.2, 49.3 39.4, 45.8 43.2 "
    "C 39.6 46.4, 24.4 46.4, 18.2 43.2 Z"
)

MONO_SHOULDERS_LOWER = (
    "M 14.4 48.2 "
    "C 21.8 52.6, 42.2 52.6, 49.6 48.2 "
    "C 51.4 50.8, 52.4 54.0, 52.6 56.6 "
    "C 52.7 57.6, 51.8 58.4, 50.7 58.4 "
    "L 45.8 58.4 "
    "C 44.8 53.6, 40.4 51.2, 32.0 51.2 "
    "C 23.6 51.2, 19.2 53.6, 18.2 58.4 "
    "L 13.3 58.4 "
    "C 12.2 58.4, 11.3 57.6, 11.4 56.6 "
    "C 11.6 54.0, 12.6 50.8, 14.4 48.2 Z"
)

# Pengby Model Runner: the same chick as a rocket lifting off. The face, the eyes, the beak and the collar are the
# ones above, in the same coordinates; the hood rises to a nose cone, the flippers sweep back into fins, and the body
# narrows to a nozzle with a flame under it. It is taller than the mark, so it has a box of its own, cropped to the
# drawing. That box was picked for how the eyes and the collar land on whole pixels at 16, 24 and 32px.
RUNNER_BOX = "-1.5 8.2 67 67"
RUNNER_TOP, RUNNER_BOTTOM = 8.8, 74.9

RUNNER_HULL_PATH = (
    "M 18.5 42.6 "
    "C 14.8 38.9, 13.0 33.8, 13.2 28.4 "
    "C 13.5 17.8, 23.6 8.8, 32.0 8.8 "
    "C 40.4 8.8, 50.5 17.8, 50.8 28.4 "
    "C 51.0 33.8, 49.2 38.9, 45.5 42.6 "
    "C 47.9 47.2, 47.0 52.4, 42.4 57.2 "
    "C 41.8 57.8, 41.0 58.1, 40.1 58.1 "
    "L 23.9 58.1 "
    "C 23.0 58.1, 22.2 57.8, 21.6 57.2 "
    "C 17.0 52.4, 16.1 47.2, 18.5 42.6 Z"
)

RUNNER_BELLY_PATH = (
    "M 21.2 46.0 "
    "C 26.6 49.0, 37.4 49.0, 42.8 46.0 "
    "C 43.4 51.4, 38.6 55.5, 32.0 55.5 "
    "C 25.4 55.5, 20.6 51.4, 21.2 46.0 Z"
)

RUNNER_FINS_PATH = (
    "M 17.2 49.2 "
    "C 10.4 51.9, 6.7 57.6, 6.7 64.7 "
    "C 6.7 66.1, 8.3 66.7, 9.2 65.6 "
    "C 12.6 61.6, 17.2 59.1, 23.5 58.1 "
    "C 20.1 55.8, 17.9 52.9, 17.2 49.2 Z "
    "M 46.8 49.2 "
    "C 53.6 51.9, 57.3 57.6, 57.3 64.7 "
    "C 57.3 66.1, 55.7 66.7, 54.8 65.6 "
    "C 51.4 61.6, 46.8 59.1, 40.5 58.1 "
    "C 43.9 55.8, 46.1 52.9, 46.8 49.2 Z"
)

RUNNER_NOZZLE_PATH = (
    "M 25.0 58.1 L 39.0 58.1 L 38.2 60.7 "
    "C 38.0 61.4, 37.4 61.8, 36.7 61.8 "
    "L 27.3 61.8 "
    "C 26.6 61.8, 26.0 61.4, 25.8 60.7 Z"
)

RUNNER_FLAME_PATH = (
    "M 26.1 61.8 "
    "C 22.2 66.6, 27.0 69.6, 30.6 74.2 "
    "C 31.3 75.1, 32.7 75.1, 33.4 74.2 "
    "C 37.0 69.6, 41.8 66.6, 37.9 61.8 Z"
)

RUNNER_FLAME_CORE_PATH = (
    "M 29.0 61.8 "
    "C 26.9 64.5, 29.4 66.4, 31.2 68.6 "
    "C 31.6 69.1, 32.4 69.1, 32.8 68.6 "
    "C 34.6 66.4, 37.1 64.5, 35.0 61.8 Z"
)

# In one colour the body is the space between the collar, the fins and the flame, as the belly is in the mark: four
# solid shapes hold at 16px where outlines would fill in.
RUNNER_MONO_HOOD = (
    "M 18.2 43.2 "
    "C 14.7 39.4, 13.0 34.2, 13.2 28.4 "
    "C 13.5 17.8, 23.6 8.8, 32.0 8.8 "
    "C 40.4 8.8, 50.5 17.8, 50.8 28.4 "
    "C 51.0 34.2, 49.3 39.4, 45.8 43.2 "
    "C 39.6 46.4, 24.4 46.4, 18.2 43.2 Z"
)

RUNNER_MONO_FINS = (
    "M 15.9 50.2 "
    "C 9.8 53.0, 6.7 58.4, 6.7 64.7 "
    "C 6.7 66.1, 8.3 66.7, 9.2 65.6 "
    "C 12.4 61.8, 16.6 59.3, 22.8 58.2 "
    "C 19.4 56.1, 17.0 53.6, 15.9 50.2 Z "
    "M 48.1 50.2 "
    "C 54.2 53.0, 57.3 58.4, 57.3 64.7 "
    "C 57.3 66.1, 55.7 66.7, 54.8 65.6 "
    "C 51.6 61.8, 47.4 59.3, 41.2 58.2 "
    "C 44.6 56.1, 47.0 53.6, 48.1 50.2 Z"
)

RUNNER_MONO_FLAME = (
    "M 26.5 58.4 "
    "C 21.6 64.6, 27.2 69.4, 30.6 74.2 "
    "C 31.3 75.1, 32.7 75.1, 33.4 74.2 "
    "C 36.8 69.4, 42.4 64.6, 37.5 58.4 Z"
)


def face_markup(*, face: str, face_shade: str, ink: str, beak: str, beak_hi: str, blush: str) -> str:
    """The heart face with its cheeks, eyes and beak: the same on every drawing of the chick."""
    return (
        f'<path d="{HEART_FACE_MASK_PATH}" fill="{face}"/>'
        # Soft chin shadow inside bottom of face mask for subtle warmth
        f'<path d="M 21.8 39.4 C 25.4 42.4, 38.6 42.4, 42.2 39.4 C 39.2 43.2, 24.8 43.2, 21.8 39.4 Z" fill="{face_shade}"/>'
        # Rosy cozy cheek dots
        f'<ellipse cx="21.0" cy="35.6" rx="2.55" ry="1.55" fill="{blush}" opacity="0.72"/>'
        f'<ellipse cx="43.0" cy="35.6" rx="2.55" ry="1.55" fill="{blush}" opacity="0.72"/>'
        # Glossy adorable eyes
        f'<circle cx="24.8" cy="30.6" r="2.65" fill="{ink}"/>'
        f'<circle cx="23.8" cy="29.5" r="0.92" fill="#FFFFFF"/>'
        f'<circle cx="39.2" cy="30.6" r="2.65" fill="{ink}"/>'
        f'<circle cx="38.2" cy="29.5" r="0.92" fill="#FFFFFF"/>'
        # Cheerful beak with subtle soft outline & highlight
        f'<path d="{BEAK_PATH}" fill="{beak}" stroke="{ink}" stroke-width="1.35" stroke-linejoin="round"/>'
        f'<path d="M 30.2 31.8 C 31.2 31.3, 32.8 31.3, 33.8 31.8" stroke="{beak_hi}" stroke-width="0.95" stroke-linecap="round" opacity="0.8"/>'
    )


def collar_markup(*, collar: str, collar_hi: str) -> str:
    return (
        f'<g id="pengby-collar">'
        f'<path d="{COLLAR_PATH}" fill="{collar}"/>'
        f'<path d="M 18.4 44.7 C 24.8 48.5, 39.2 48.5, 45.6 44.7" stroke="{collar_hi}" stroke-width="0.95" stroke-linecap="round" opacity="0.5"/>'
        f'</g>'
    )


def full_color_penguin_group(
    *,
    hood_top: str = "#2C2E35",
    hood_bot: str = "#1D1F25",
    face: str = "#FAF7F2",
    face_shade: str = "#EFE9DF",
    ink: str = "#18191D",
    beak: str = "#E27636",
    beak_hi: str = "#F49A5E",
    blush: str = "#F2A894",
    collar: str = "#DF7336",
    collar_hi: str = "#F29861",
    bleed_body: bool = True,
    grad_id: str = "hoodGrad",
) -> str:
    outer = PENGUIN_ICON_OUTER_PATH if bleed_body else PENGUIN_MARK_OUTER_PATH
    belly = BELLY_ICON_PATH if bleed_body else BELLY_MARK_PATH
    return (
        f'<defs>'
        f'<linearGradient id="{grad_id}" x1="0" y1="0" x2="0" y2="1">'
        f'<stop offset="0" stop-color="{hood_top}"/><stop offset="1" stop-color="{hood_bot}"/>'
        f'</linearGradient>'
        f'</defs>'
        f'<g id="pengby-body">'
        f'<path d="{outer}" fill="url(#{grad_id})"/>'
        f'<path d="{belly}" fill="{face}"/>'
        f'{face_markup(face=face, face_shade=face_shade, ink=ink, beak=beak, beak_hi=beak_hi, blush=blush)}'
        f'</g>'
        f'{collar_markup(collar=collar, collar_hi=collar_hi)}'
    )


# What a mask takes out of a one-colour hood: the face, with the eyes and the beak left standing in it.
MONO_FACE_CUTOUT = (
    f'<path d="{HEART_FACE_MASK_PATH}" fill="#000000"/>'
    # Restore solid eyes & beak outline inside the transparent heart-face!
    f'<circle cx="24.8" cy="30.6" r="2.75" fill="#FFFFFF"/>'
    f'<circle cx="23.8" cy="29.5" r="0.85" fill="#000000"/>'
    f'<circle cx="39.2" cy="30.6" r="2.75" fill="#FFFFFF"/>'
    f'<circle cx="38.2" cy="29.5" r="0.85" fill="#000000"/>'
    f'<path d="{BEAK_PATH}" fill="#FFFFFF" stroke="#FFFFFF" stroke-width="1.2" stroke-linejoin="round"/>'
    f'<path d="M 29.4 33.4 C 30.6 34.4, 33.4 34.4, 34.6 33.4" stroke="#000000" stroke-width="1.3" stroke-linecap="round" fill="none"/>'
)


def mono_penguin_group(fill: str = "currentColor", collar_fill: str | None = None, mask_id: str = "pengMask") -> str:
    """
    Razor-sharp 1-color Pengby silhouette (matches panel 04!):
    Heart-shaped face mask cleanly knocked out with genuine transparency via SVG mask,
    keeping adorable glossy eyes, cute outlined beak, and separable collar crisp down to 16px!
    """
    c_fill = collar_fill or fill
    return (
        f'<defs><mask id="{mask_id}">'
        f'<rect width="64" height="64" fill="#FFFFFF"/>'
        f'{MONO_FACE_CUTOUT}'
        f'</mask></defs>'
        f'<g id="pengby-body" fill="{fill}">'
        f'<path d="{MONO_HEAD_SHOULDERS_UPPER}" mask="url(#{mask_id})"/>'
        f'<path d="{MONO_SHOULDERS_LOWER}"/>'
        f'</g>'
        f'<g id="pengby-collar">'
        f'<path d="{COLLAR_PATH}" fill="{c_fill}"/>'
        f'</g>'
    )


def runner_group(
    *,
    hood_top: str = "#343740",
    hood_bot: str = "#22242B",
    face: str = "#FAF7F2",
    face_shade: str = "#EFE9DF",
    copper: str = "#DF7336",
    nozzle: str = "#5B6170",
    grad_id: str = "runnerHood",
) -> str:
    """Pengby Model Runner's chick in full colour, in RUNNER_BOX."""
    return (
        f'<defs>'
        f'<linearGradient id="{grad_id}" x1="0" y1="0" x2="0" y2="1">'
        f'<stop offset="0" stop-color="{hood_top}"/><stop offset="1" stop-color="{hood_bot}"/>'
        f'</linearGradient>'
        f'<linearGradient id="{grad_id}Flame" x1="0" y1="0" x2="0" y2="1">'
        f'<stop offset="0" stop-color="#F59252"/><stop offset="1" stop-color="{copper}"/>'
        f'</linearGradient>'
        f'</defs>'
        f'<g id="runner-thrust">'
        f'<path d="{RUNNER_FLAME_PATH}" fill="url(#{grad_id}Flame)"/>'
        f'<path d="{RUNNER_FLAME_CORE_PATH}" fill="#FFD28A"/>'
        f'<path d="{RUNNER_NOZZLE_PATH}" fill="{nozzle}"/>'
        f'</g>'
        f'<path id="runner-fins" d="{RUNNER_FINS_PATH}" fill="{copper}"/>'
        f'<g id="pengby-body">'
        f'<path d="{RUNNER_HULL_PATH}" fill="url(#{grad_id})"/>'
        f'<path d="{RUNNER_BELLY_PATH}" fill="{face}"/>'
        f'{face_markup(face=face, face_shade=face_shade, ink="#18191D", beak="#E27636", beak_hi="#F49A5E", blush="#F2A894")}'
        f'</g>'
        f'{collar_markup(collar=copper, collar_hi="#F29861")}'
    )


def mono_runner_group(fill: str = "currentColor", mask_id: str = "runnerMask") -> str:
    """The same rocket in one colour."""
    return (
        f'<defs><mask id="{mask_id}">'
        f'<rect width="64" height="64" fill="#FFFFFF"/>'
        f'{MONO_FACE_CUTOUT}'
        f'</mask></defs>'
        f'<g fill="{fill}">'
        f'<path d="{RUNNER_MONO_HOOD}" mask="url(#{mask_id})"/>'
        f'<path d="{COLLAR_PATH}"/>'
        f'<path d="{RUNNER_MONO_FINS}"/>'
        f'<path d="{RUNNER_MONO_FLAME}"/>'
        f'</g>'
    )


def build_svgs() -> dict[str, str]:
    sq_outer = superellipse_path(32.0, 32.0, 28.75, 28.75, n=5.0)
    sq_inner = superellipse_path(32.0, 32.0, 28.05, 28.05, n=5.0)

    svgs: dict[str, str] = {}

    # 1. Primary Dark Squircle App Icon (macOS / Web / Chrome Ext / Linux)
    svgs["app-icon.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64" fill="none">'
        '<defs>'
        '<linearGradient id="bgDark" x1="0" y1="0" x2="0" y2="1">'
        '<stop offset="0" stop-color="#1E1F24"/><stop offset="1" stop-color="#101114"/>'
        '</linearGradient>'
        f'<clipPath id="tileClip"><path d="{sq_outer}"/></clipPath>'
        '</defs>'
        f'<path d="{sq_outer}" fill="url(#bgDark)"/>'
        f'<g clip-path="url(#tileClip)"><g transform="translate(0 2.0)">'
        f'{full_color_penguin_group(hood_top="#343740", hood_bot="#22242B", bleed_body=True, grad_id="hgDark")}'
        '</g></g>'
        f'<path d="{sq_inner}" fill="none" stroke="#FFFFFF" stroke-opacity="0.14" stroke-width="1.25"/>'
        '</svg>'
    )

    # 2. Copper Accent Squircle App Icon (signature warm pop on Home Screen / Dock!)
    svgs["app-icon-copper.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64" fill="none">'
        '<defs>'
        '<linearGradient id="bgCopper" x1="0" y1="0" x2="0" y2="1">'
        '<stop offset="0" stop-color="#E47E41"/><stop offset="1" stop-color="#C9642B"/>'
        '</linearGradient>'
        f'<clipPath id="tileClipC"><path d="{sq_outer}"/></clipPath>'
        '</defs>'
        f'<path d="{sq_outer}" fill="url(#bgCopper)"/>'
        f'<g clip-path="url(#tileClipC)"><g transform="translate(0 2.0)">'
        f'{full_color_penguin_group(hood_top="#292B32", hood_bot="#1A1B20", collar="#E88547", collar_hi="#F8B07D", bleed_body=True, grad_id="hgCop")}'
        '</g></g>'
        f'<path d="{sq_inner}" fill="none" stroke="#FFFFFF" stroke-opacity="0.22" stroke-width="1.25"/>'
        '</svg>'
    )

    # 3. Light Squircle App Icon
    svgs["app-icon-light.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64" fill="none">'
        '<defs>'
        '<linearGradient id="bgLight" x1="0" y1="0" x2="0" y2="1">'
        '<stop offset="0" stop-color="#FFFFFF"/><stop offset="1" stop-color="#EFEAE2"/>'
        '</linearGradient>'
        f'<clipPath id="tileClipL"><path d="{sq_outer}"/></clipPath>'
        '</defs>'
        f'<path d="{sq_outer}" fill="url(#bgLight)"/>'
        f'<g clip-path="url(#tileClipL)"><g transform="translate(0 2.0)">'
        f'{full_color_penguin_group(hood_top="#2D2F37", hood_bot="#1D1F25", face="#FFFFFF", face_shade="#EDE6DC", bleed_body=True, grad_id="hgLit")}'
        '</g></g>'
        f'<path d="{sq_inner}" fill="none" stroke="#181615" stroke-opacity="0.11" stroke-width="1.25"/>'
        '</svg>'
    )

    # 4. Full-Bleed iOS App Icons (Default, Dark Mode, Tinted)
    svgs["app-icon-ios.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64" fill="none">'
        '<defs><linearGradient id="iosBg" x1="0" y1="0" x2="0" y2="1">'
        '<stop offset="0" stop-color="#E47E41"/><stop offset="1" stop-color="#C9642B"/>'
        '</linearGradient></defs>'
        '<rect width="64" height="64" fill="url(#iosBg)"/>'
        '<g transform="translate(-1.6 1.8) scale(1.05)">'
        f'{full_color_penguin_group(hood_top="#292B32", hood_bot="#1A1B20", collar="#E88547", collar_hi="#F8B07D", bleed_body=True, grad_id="hgIos")}'
        '</g></svg>'
    )

    svgs["app-icon-ios-dark.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64" fill="none">'
        '<defs><linearGradient id="iosDark" x1="0" y1="0" x2="0" y2="1">'
        '<stop offset="0" stop-color="#1E1F24"/><stop offset="1" stop-color="#0E0F12"/>'
        '</linearGradient></defs>'
        '<rect width="64" height="64" fill="url(#iosDark)"/>'
        '<g transform="translate(-1.6 1.8) scale(1.05)">'
        f'{full_color_penguin_group(hood_top="#343740", hood_bot="#22242B", bleed_body=True, grad_id="hgIosD")}'
        '</g></svg>'
    )

    svgs["app-icon-ios-tinted.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64" fill="none">'
        '<rect width="64" height="64" fill="#131417"/>'
        '<g transform="translate(0 0.5)">'
        f'{mono_penguin_group(fill="#FFFFFF", collar_fill="#A8A9AE", mask_id="iosTintMask")}'
        '</g></svg>'
    )

    # 5. Standalone Marks
    svgs["mark.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64" fill="none">'
        f'{full_color_penguin_group(hood_top="#343740", hood_bot="#22242B", bleed_body=False, grad_id="hgMark")}'
        '</svg>'
    )

    svgs["mark-light.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64" fill="none">'
        f'{full_color_penguin_group(hood_top="#2B2D35", hood_bot="#1B1D23", face="#FFFFFF", bleed_body=False, grad_id="hgMarkL")}'
        '</svg>'
    )

    svgs["mark-mono.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64" fill="none">'
        f'{mono_penguin_group(fill="currentColor", mask_id="monoMask")}'
        '</svg>'
    )

    # 6. Favicon (16px-optimized dark tile + crisp heart-face + copper beak/collar)
    svgs["favicon.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64" fill="none">'
        '<rect x="2" y="2" width="60" height="60" rx="14" fill="#131418"/>'
        '<g transform="translate(-1.3 -0.6) scale(1.04)">'
        f'<path d="{HEART_FACE_MASK_PATH}" fill="#FAF7F2"/>'
        '<circle cx="24.6" cy="30.6" r="3.0" fill="#131418"/>'
        '<circle cx="39.4" cy="30.6" r="3.0" fill="#131418"/>'
        f'<path d="{BEAK_PATH}" fill="#E47A3C"/>'
        f'<path d="{COLLAR_PATH}" fill="#E47A3C"/>'
        '</g></svg>'
    )

    # 7. Wordmarks & Horizontal Lockups
    # The penguin is 86 units tall and centred on the capital's middle (y 45), its feet on the line the g and y reach
    # down to. It starts at the box's left edge and stands 14 to 18 units from the P. The type stays at y=72, size 76:
    # the apps align other text to that baseline. The box is wide enough for the faces the stack falls back to.
    font_stack = '-apple-system, BlinkMacSystemFont, "SF Pro Display", "Segoe UI", Inter, "Helvetica Neue", Arial, sans-serif'
    for suffix, text_fill, mark_markup in [
        ("", "#FFFFFF", full_color_penguin_group(hood_top="#343740", hood_bot="#22242B", bleed_body=False, grad_id="hgLockD")),
        ("-light", "#141312", full_color_penguin_group(hood_top="#2B2D35", hood_bot="#1B1D23", face="#FFFFFF", bleed_body=False, grad_id="hgLockL")),
        ("-mono", "currentColor", mono_penguin_group(fill="currentColor", mask_id="lockMonoMask")),
    ]:
        svgs[f"wordmark{suffix}.svg"] = (
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 285 84" width="285" height="84" fill="none">'
            f'<text x="4" y="64" font-family=\'{font_stack}\' font-size="76" font-weight="600" letter-spacing="-2.4" fill="{text_fill}">Pengby</text>'
            f'</svg>'
        )
        svgs[f"lockup{suffix}.svg"] = (
            f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 359 96" width="359" height="96" fill="none">'
            f'<g transform="translate(-19.5 -17) scale(1.8)">{mark_markup}</g>'
            f'<text x="96" y="72" font-family=\'{font_stack}\' font-size="76" font-weight="600" letter-spacing="-2.4" fill="{text_fill}">Pengby</text>'
            f'</svg>'
        )

    # 8. Open Graph Card (1200x630 for pengby.com)
    svgs["og-image.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1200 630" width="1200" height="630" fill="none">'
        '<defs>'
        '<radialGradient id="ogGlow" cx="24%" cy="50%" r="55%">'
        '<stop offset="0" stop-color="#DF7336" stop-opacity="0.18"/>'
        '<stop offset="1" stop-color="#111216" stop-opacity="0"/>'
        '</radialGradient>'
        f'<clipPath id="ogClip"><path d="{sq_outer}"/></clipPath>'
        '</defs>'
        '<rect width="1200" height="630" fill="#111216"/>'
        '<rect width="1200" height="630" fill="url(#ogGlow)"/>'
        '<g transform="translate(120 165) scale(4.6875)">'
        f'<path d="{sq_outer}" fill="#1B1C22"/>'
        f'<g clip-path="url(#ogClip)"><g transform="translate(0 2.0)">'
        f'{full_color_penguin_group(hood_top="#343740", hood_bot="#22242B", bleed_body=True, grad_id="hgOg")}'
        '</g></g>'
        f'<path d="{sq_inner}" fill="none" stroke="#FFFFFF" stroke-opacity="0.16" stroke-width="1.25"/>'
        '</g>'
        f'<text x="462" y="295" font-family=\'{font_stack}\' font-size="112" font-weight="600" letter-spacing="-3.6" fill="#FAF7F2">Pengby</text>'
        f'<text x="466" y="356" font-family=\'{font_stack}\' font-size="31" font-weight="400" letter-spacing="-0.3" fill="#B6B1AA">The open-source AI agent for terminal,</text>'
        f'<text x="466" y="398" font-family=\'{font_stack}\' font-size="31" font-weight="400" letter-spacing="-0.3" fill="#B6B1AA">desktop, browser &amp; mobile.</text>'
        f'<text x="466" y="466" font-family=\'{font_stack}\' font-size="27" font-weight="500" fill="#DF7336">pengby.com</text>'
        '</svg>'
    )

    # 9. Pengby Model Runner: the chick as a rocket, for dark and light grounds, in one colour, and on the icon's tile
    runner_open = f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{RUNNER_BOX}" width="64" height="64" fill="none">'
    svgs["runner-mark.svg"] = f'{runner_open}{runner_group(grad_id="rhMark")}</svg>'
    svgs["runner-mark-light.svg"] = (
        f'{runner_open}{runner_group(hood_top="#2B2D35", hood_bot="#1B1D23", face="#FFFFFF", grad_id="rhMarkL")}</svg>'
    )
    svgs["runner-mark-mono.svg"] = f'{runner_open}{mono_runner_group(mask_id="runnerMonoMask")}</svg>'
    # Centred on the tile, with the flame's light on the ground under it.
    runner_scale = 0.76
    runner_y = 32.0 - runner_scale * (RUNNER_TOP + RUNNER_BOTTOM) / 2
    svgs["runner-app-icon.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64" fill="none">'
        '<defs>'
        '<linearGradient id="bgRunner" x1="0" y1="0" x2="0" y2="1">'
        '<stop offset="0" stop-color="#1E1F24"/><stop offset="1" stop-color="#101114"/>'
        '</linearGradient>'
        '<radialGradient id="runnerGlow" gradientUnits="userSpaceOnUse" cx="32" cy="58" r="30">'
        '<stop offset="0" stop-color="#F59252" stop-opacity="0.32"/><stop offset="1" stop-color="#DF7336" stop-opacity="0"/>'
        '</radialGradient>'
        f'<clipPath id="tileClipR"><path d="{sq_outer}"/></clipPath>'
        '</defs>'
        f'<path d="{sq_outer}" fill="url(#bgRunner)"/>'
        f'<path d="{sq_outer}" fill="url(#runnerGlow)"/>'
        f'<g clip-path="url(#tileClipR)"><g transform="translate({32.0 * (1 - runner_scale):.2f} {runner_y:.2f}) scale({runner_scale})">'
        f'{runner_group(grad_id="rhTile")}'
        '</g></g>'
        f'<path d="{sq_inner}" fill="none" stroke="#FFFFFF" stroke-opacity="0.14" stroke-width="1.25"/>'
        '</svg>'
    )

    return svgs


def write_android_drawables() -> None:
    fg = f'''<?xml version="1.0" encoding="utf-8"?>
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="108dp"
    android:height="108dp"
    android:viewportWidth="108"
    android:viewportHeight="108">
    <group android:translateX="22" android:translateY="22">
        <path android:fillColor="#292B32" android:pathData="{PENGUIN_MARK_OUTER_PATH}"/>
        <path android:fillColor="#FAF7F2" android:pathData="{BELLY_MARK_PATH}"/>
        <path android:fillColor="#FAF7F2" android:pathData="{HEART_FACE_MASK_PATH}"/>
        <path android:fillColor="#18191D" android:pathData="M24.8,27.95a2.65,2.65 0 1,0 0,5.3a2.65,2.65 0 1,0 0,-5.3z"/>
        <path android:fillColor="#FFFFFF" android:pathData="M23.8,28.58a0.92,0.92 0 1,0 0,1.84a0.92,0.92 0 1,0 0,-1.84z"/>
        <path android:fillColor="#18191D" android:pathData="M39.2,27.95a2.65,2.65 0 1,0 0,5.3a2.65,2.65 0 1,0 0,-5.3z"/>
        <path android:fillColor="#FFFFFF" android:pathData="M38.2,28.58a0.92,0.92 0 1,0 0,1.84a0.92,0.92 0 1,0 0,-1.84z"/>
        <path android:fillColor="#E27636" android:strokeColor="#18191D" android:strokeWidth="1.35" android:strokeLineJoin="round" android:pathData="{BEAK_PATH}"/>
        <path android:fillColor="#DF7336" android:pathData="{COLLAR_PATH}"/>
    </group>
</vector>
'''
    bg = '''<?xml version="1.0" encoding="utf-8"?>
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="108dp"
    android:height="108dp"
    android:viewportWidth="108"
    android:viewportHeight="108">
    <path android:fillColor="#141519" android:pathData="M0,0h108v108h-108z"/>
</vector>
'''
    # Android monochrome / notification vectors use evenOdd fillType for transparent heart face mask!
    mono = f'''<?xml version="1.0" encoding="utf-8"?>
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="108dp"
    android:height="108dp"
    android:viewportWidth="108"
    android:viewportHeight="108">
    <group android:translateX="22" android:translateY="22">
        <path android:fillColor="#FFFFFF" android:fillType="evenOdd" android:pathData="{MONO_HEAD_SHOULDERS_UPPER} {HEART_FACE_MASK_PATH}"/>
        <path android:fillColor="#FFFFFF" android:pathData="M24.8,27.95a2.65,2.65 0 1,0 0,5.3a2.65,2.65 0 1,0 0,-5.3z"/>
        <path android:fillColor="#FFFFFF" android:pathData="M39.2,27.95a2.65,2.65 0 1,0 0,5.3a2.65,2.65 0 1,0 0,-5.3z"/>
        <path android:fillColor="#FFFFFF" android:pathData="{BEAK_PATH}"/>
        <path android:fillColor="#FFFFFF" android:pathData="{COLLAR_PATH}"/>
        <path android:fillColor="#FFFFFF" android:pathData="{MONO_SHOULDERS_LOWER}"/>
    </group>
</vector>
'''
    notif = f'''<?xml version="1.0" encoding="utf-8"?>
<vector xmlns:android="http://schemas.android.com/apk/res/android"
    android:width="24dp"
    android:height="24dp"
    android:viewportWidth="64"
    android:viewportHeight="64">
    <path android:fillColor="#FFFFFF" android:fillType="evenOdd" android:pathData="{MONO_HEAD_SHOULDERS_UPPER} {HEART_FACE_MASK_PATH}"/>
    <path android:fillColor="#FFFFFF" android:pathData="M24.8,27.95a2.65,2.65 0 1,0 0,5.3a2.65,2.65 0 1,0 0,-5.3z"/>
    <path android:fillColor="#FFFFFF" android:pathData="M39.2,27.95a2.65,2.65 0 1,0 0,5.3a2.65,2.65 0 1,0 0,-5.3z"/>
    <path android:fillColor="#FFFFFF" android:pathData="{BEAK_PATH}"/>
    <path android:fillColor="#FFFFFF" android:pathData="{COLLAR_PATH}"/>
    <path android:fillColor="#FFFFFF" android:pathData="{MONO_SHOULDERS_LOWER}"/>
</vector>
'''
    (ANDROID_DIR / "ic_launcher_foreground.xml").write_text(fg)
    (ANDROID_DIR / "ic_launcher_background.xml").write_text(bg)
    (ANDROID_DIR / "ic_launcher_monochrome.xml").write_text(mono)
    (ANDROID_DIR / "ic_notification.xml").write_text(notif)


def render_svg(svg_str: str, width: int, height: int | None = None) -> Image.Image:
    png_bytes = resvg_py.svg_to_bytes(svg_string=svg_str, width=width, height=height or width)
    return Image.open(io.BytesIO(png_bytes)).convert("RGBA")


def main() -> None:
    svgs = build_svgs()
    for name, content in svgs.items():
        (SVG_DIR / name).write_text(content)
    write_android_drawables()

    for sz in (1024, 512, 256, 128, 96, 64, 48, 32, 16):
        render_svg(svgs["app-icon.svg"], sz, sz).save(PNG_DIR / f"app-icon-{sz}.png")
    render_svg(svgs["app-icon-copper.svg"], 1024, 1024).save(PNG_DIR / "app-icon-copper-1024.png")
    render_svg(svgs["app-icon-light.svg"], 1024, 1024).save(PNG_DIR / "app-icon-light-1024.png")
    render_svg(svgs["app-icon-ios.svg"], 1024, 1024).convert("RGB").save(PNG_DIR / "ios-AppIcon-1024.png")
    render_svg(svgs["app-icon-ios-dark.svg"], 1024, 1024).convert("RGB").save(PNG_DIR / "ios-AppIcon-dark-1024.png")
    render_svg(svgs["app-icon-ios-tinted.svg"], 1024, 1024).convert("RGB").save(PNG_DIR / "ios-AppIcon-tinted-1024.png")
    render_svg(svgs["mark.svg"], 512, 512).save(PNG_DIR / "mark-512.png")
    render_svg(svgs["runner-mark.svg"], 512, 512).save(PNG_DIR / "runner-mark-512.png")
    render_svg(svgs["runner-app-icon.svg"], 512, 512).save(PNG_DIR / "runner-app-icon-512.png")
    render_svg(svgs["wordmark.svg"], 1200, 354).save(PNG_DIR / "wordmark-1200.png")
    render_svg(svgs["lockup.svg"], 1600, 441).save(PNG_DIR / "lockup-1600.png")
    render_svg(svgs["og-image.svg"], 1200, 630).convert("RGB").save(PNG_DIR / "og-image.png")

    base_icon = render_svg(svgs["app-icon.svg"], 256, 256)
    base_icon.save(ROOT / "icon.ico", format="ICO", sizes=[(16, 16), (32, 32), (48, 48), (128, 128), (256, 256)])
    base_fav = render_svg(svgs["favicon.svg"], 64, 64)
    base_fav.save(ROOT / "favicon.ico", format="ICO", sizes=[(16, 16), (32, 32), (48, 48)])

    # Visual QA Contact Sheet
    sheet = Image.new("RGBA", (1440, 1320), (244, 241, 236, 255))
    draw = ImageDraw.Draw(sheet)

    row1 = [
        ("app-icon.svg", "Dark Squircle"),
        ("app-icon-copper.svg", "Copper Squircle"),
        ("app-icon-light.svg", "Light Squircle"),
        ("app-icon-ios-dark.svg", "iOS Dark"),
        ("app-icon-ios-tinted.svg", "iOS Tinted"),
    ]
    for idx, (fname, label) in enumerate(row1):
        x = 50 + idx * 270
        img = render_svg(svgs[fname], 220, 220)
        sheet.alpha_composite(img, (x, 50))
        draw.text((x + 10, 280), label, fill=(40, 38, 36, 255))

    draw.rounded_rectangle((50, 330, 700, 520), radius=18, fill=(17, 18, 22, 255))
    lock_dark = render_svg(svgs["lockup.svg"], 468, 129)
    sheet.alpha_composite(lock_dark, (141, 360))
    draw.text((65, 495), "Dark Lockup (SVG)", fill=(160, 156, 150, 255))

    draw.rounded_rectangle((730, 330, 1390, 520), radius=18, fill=(255, 253, 249, 255), outline=(220, 214, 206, 255))
    lock_light = render_svg(svgs["lockup-light.svg"], 468, 129)
    sheet.alpha_composite(lock_light, (826, 360))
    draw.text((745, 495), "Light Lockup (SVG)", fill=(80, 76, 72, 255))

    draw.rounded_rectangle((50, 555, 690, 1005), radius=18, fill=(255, 255, 255, 255), outline=(220, 214, 206, 255))
    draw.text((75, 575), "Micro-scale & 1-color Monochrome Tests (actual rendered SVGs)", fill=(40, 38, 36, 255))
    mono_black = svgs["mark-mono.svg"].replace("currentColor", "#141519")
    mono_white = svgs["mark-mono.svg"].replace("currentColor", "#FAF7F2")

    x_cur = 75
    for sz in (128, 64, 32, 16):
        im = render_svg(svgs["app-icon.svg"], sz, sz)
        sheet.alpha_composite(im, (x_cur, 620 + (128 - sz) // 2))
        draw.text((x_cur, 756), f"{sz}px", fill=(80, 76, 72, 255))
        x_cur += sz + 26

    for sz in (48, 32, 16):
        im = render_svg(svgs["favicon.svg"], sz, sz)
        sheet.alpha_composite(im, (x_cur, 620 + (128 - sz) // 2))
        draw.text((x_cur, 756), f"fav{sz}", fill=(80, 76, 72, 255))
        x_cur += sz + 24

    x_cur = 75
    for sz in (128, 64, 32, 16):
        im = render_svg(mono_black, sz, sz)
        sheet.alpha_composite(im, (x_cur, 800 + (128 - sz) // 2))
        draw.text((x_cur, 938), f"m{sz}", fill=(80, 76, 72, 255))
        x_cur += sz + 24

    draw.rounded_rectangle((395, 800, 665, 965), radius=14, fill=(19, 20, 24, 255))
    x_cur = 415
    for sz in (96, 32, 16):
        im = render_svg(mono_white, sz, sz)
        sheet.alpha_composite(im, (x_cur, 822 + (96 - sz) // 2))
        draw.text((x_cur, 930), f"{sz}px", fill=(180, 176, 170, 255))
        x_cur += sz + 26

    og = render_svg(svgs["og-image.svg"], 660, 346)
    sheet.alpha_composite(og, (730, 595))
    draw.text((735, 565), "Open Graph Preview Card (1200x630 SVG)", fill=(40, 38, 36, 255))

    draw.text((50, 1030), "Pengby Model Runner: app icon, dark, light and 1-color marks beside Pengby's own", fill=(40, 38, 36, 255))
    grounds = [
        ((17, 18, 22, 255), "runner-mark.svg", "mark.svg", None),
        ((255, 255, 255, 255), "runner-mark-light.svg", "mark-light.svg", None),
        ((19, 20, 24, 255), "runner-mark-mono.svg", "mark-mono.svg", "#FAF7F2"),
        ((255, 255, 255, 255), "runner-mark-mono.svg", "mark-mono.svg", "#141519"),
    ]
    sheet.alpha_composite(render_svg(svgs["runner-app-icon.svg"], 220, 220), (50, 1060))
    for idx, (ground, runner_name, mark_name, tint) in enumerate(grounds):
        x = 290 + idx * 276
        draw.rounded_rectangle((x, 1060, x + 264, 1280), radius=18, fill=ground)
        runner_svg, mark_svg = svgs[runner_name], svgs[mark_name].replace('viewBox="0 0 64 64"', 'viewBox="6 8.5 52 52"')
        if tint:
            runner_svg, mark_svg = runner_svg.replace("currentColor", tint), mark_svg.replace("currentColor", tint)
        sheet.alpha_composite(render_svg(mark_svg, 108, 108), (x + 20, 1076))
        sheet.alpha_composite(render_svg(runner_svg, 108, 108), (x + 136, 1076))
        x_cur = x + 24
        for sz in (48, 32, 24, 16):
            sheet.alpha_composite(render_svg(runner_svg, sz, sz), (x_cur, 1236 - sz // 2))
            x_cur += sz + 26

    qa_path = ROOT / "qa-contact-sheet.png"
    sheet.convert("RGB").save(qa_path)
    print(f"Generated Pengby brand kit ({len(svgs)} SVGs + PNGs + ICOs + Android XMLs) and QA sheet at {qa_path}")


if __name__ == "__main__":
    main()
