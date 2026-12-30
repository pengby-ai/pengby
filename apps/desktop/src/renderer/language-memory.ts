/** The memory limit of a server's language servers, as `language-settings` gives it. */
export interface LanguageSettingsValue {
  /** In effect here, in MiB; 0 is no limit. */
  maxMemoryMb: number;
  /** Saved for every project; null when none is. */
  globalMaxMemoryMb: number | null;
  /** What stands when none is saved. */
  inheritedMaxMemoryMb: number;
  source: "default" | "system" | "global" | "project";
  sourceFile: string | null;
}

/** The choice that takes the saved limit out again. */
export const usual = "usual";
const sizes = [1, 2, 4, 8, 16].map((size) => size * 1024);

/** A limit as a person reads it: "2 GB", "768 MB". */
export function memorySize(limit: number, locale: string) {
  const [unit, value] = limit >= 1024 ? (["gigabyte", limit / 1024] as const) : (["megabyte", limit] as const);
  return new Intl.NumberFormat(locale, { style: "unit", unit, unitDisplay: "short", maximumFractionDigits: 1 }).format(value);
}

/** The limits to choose from, smallest first and none last, with a saved one
 * that is no round size in its place. The usual one stands once, as such. */
export function memoryChoices(value: LanguageSettingsValue): (number | typeof usual)[] {
  const saved = value.globalMaxMemoryMb;
  const all = new Set([...sizes, value.inheritedMaxMemoryMb, ...(saved === null ? [] : [saved])]);
  const none = Number.MAX_SAFE_INTEGER;
  return [...all, 0]
    .filter((limit, index, list) => list.indexOf(limit) === index)
    .sort((a, b) => (a || none) - (b || none))
    .map((limit) => (limit === value.inheritedMaxMemoryMb ? usual : limit));
}

/** The choice that stands for the saved limit. */
export const memoryChoice = (value: LanguageSettingsValue) =>
  value.globalMaxMemoryMb === null || value.globalMaxMemoryMb === value.inheritedMaxMemoryMb
    ? usual
    : value.globalMaxMemoryMb;
