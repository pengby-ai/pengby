import type { Preferences } from "../shared";
import { themeColors } from "../themes";

/** Draws the page in the chosen theme, palette and text size. */
export function applyAppearance(
  look: Pick<Preferences, "theme" | "palette" | "fontSize">,
  systemDark: boolean,
) {
  const appearance = look.theme === "system" ? (systemDark ? "dark" : "light") : look.theme;
  const root = document.documentElement;
  root.dataset.theme = appearance;
  root.dataset.palette = look.palette;
  root.style.colorScheme = appearance;
  for (const [key, color] of Object.entries(themeColors(look.palette, appearance)))
    root.style.setProperty("--" + key, color);
  root.style.setProperty("--font-size", look.fontSize + "px");
}
