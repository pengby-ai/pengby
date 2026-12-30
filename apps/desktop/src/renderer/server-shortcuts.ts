import { shortcutLabel } from "./search";

/** The first nine places in the server switcher have a shortcut each:
 * Option, Command and the place's number (Ctrl, Alt and the number elsewhere). */
const NUMBERED = 9;

type Keys = Pick<KeyboardEvent, "metaKey" | "ctrlKey" | "altKey" | "shiftKey"> & {
  code?: string;
  getModifierState?: (key: string) => boolean;
};

/** Whether exactly the shortcut's modifiers are down. AltGr, which types
 * characters with the digits of many layouts, reads as Ctrl and Alt too. */
export function holdsServerKeys(event: Keys, platform: string) {
  if (!event.altKey || event.shiftKey || event.getModifierState?.("AltGraph")) return false;
  return platform === "darwin"
    ? event.metaKey && !event.ctrlKey
    : event.ctrlKey && !event.metaKey;
}

/** The place a key press asks for, counted from 0. The key's position
 * decides: Option turns the digit into another character. */
export function serverShortcutIndex(event: Keys, platform: string) {
  const digit = /^Digit([1-9])$/.exec(event.code ?? "")?.[1];
  return digit && holdsServerKeys(event, platform) ? Number(digit) - 1 : undefined;
}

/** How a place's shortcut is written: the keys held, and its number. */
export function serverShortcut(index: number, platform: string) {
  if (index >= NUMBERED) return undefined;
  return {
    held: platform === "darwin"
      ? shortcutLabel("Alt+Mod", platform).replaceAll(" ", "")
      : shortcutLabel("Mod+Alt", platform) + "+",
    key: String(index + 1),
    /** As `aria-keyshortcuts` spells it. */
    aria: (platform === "darwin" ? "Alt+Meta+" : "Control+Alt+") + (index + 1),
  };
}

/** Your other computers as the switcher lists them: the ones opened before
 * in the order they were added, whether or not they are connected now, so
 * each keeps its number; then the rest as they came. */
export function steadyOrder<T extends { id: string }>(computers: T[], opened: string[]) {
  const place = (item: T) => {
    const index = opened.indexOf(item.id);
    return index < 0 ? opened.length : index;
  };
  return [...computers].sort((a, b) => place(a) - place(b));
}
