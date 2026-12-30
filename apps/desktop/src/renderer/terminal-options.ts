import type { ITerminalOptions } from "@xterm/xterm";

/** Lines a terminal view keeps above its screen. */
export const SCROLLBACK = 5000;

/**
 * The least contrast terminal text keeps against what it is drawn on
 * (xterm's `minimumContrastRatio`; dim text needs half). Text in a colour
 * under it, such as black on the dark page or white on the light one, is
 * made lighter or darker until it has that much. 3:1 lifts text that would
 * vanish and leaves a program's own muted colours (comments in Solarized or
 * One Dark) apart from its body text; backgrounds, and box and block
 * characters, keep their colours.
 */
export const MINIMUM_CONTRAST = 3;

/** Matches find marks and counts at most; more would slow the terminal's output down. */
export const FIND_LIMIT = 1000;

/**
 * A little air between lines. The box characters that frame tables and
 * full-screen programs are drawn by the font, whose upright bars reach this
 * far and no farther: at 1.2 they fall apart into dashes. Extra space
 * between letters breaks the level bars the same way, so there is none.
 */
export const LINE_HEIGHT = 1.15;
export const LETTER_SPACING = 0;

/** xterm's options for a terminal view, besides its colours. With
 * `screenReader` it also keeps its screen as text that VoiceOver and other
 * screen readers read, which costs some speed. */
export function terminalOptions(fontSize: number, screenReader = false): ITerminalOptions {
  return {
    fontFamily: "SFMono-Regular, Menlo, Consolas, monospace",
    fontSize,
    lineHeight: LINE_HEIGHT,
    letterSpacing: LETTER_SPACING,
    screenReaderMode: screenReader,
    cursorBlink: true,
    scrollback: SCROLLBACK,
    minimumContrastRatio: MINIMUM_CONTRAST,
    // Find marks its matches with decorations, which xterm still calls proposed.
    allowProposedApi: true,
  };
}
