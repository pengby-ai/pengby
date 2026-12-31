export const PROMPT_ENHANCE = "prompt-enhance.v1";

/** `@file` and `@agent` as they stand in a message. */
const MENTION = /(^|[\s([{"'“‘])(@[^\s@]+)/g;
const END = /[.,;:!?)\]}"'”’]+$/;

export function mentionsIn(text: string) {
  const found = new Set<string>();
  for (const match of text.matchAll(MENTION)) {
    const mention = match[2].replace(END, "");
    if (mention.length > 1) found.add(mention);
  }
  return [...found];
}

/** A rewritten draft with every mention of the first one: what the model left
 * out comes back on a line of its own, as a file or an agent named there is
 * part of what was asked. */
export function keepMentions(before: string, after: string) {
  const kept = new Set(mentionsIn(after));
  const lost = mentionsIn(before).filter((mention) => !kept.has(mention));
  const text = after.trim();
  return lost.length ? [text, lost.join(" ")].filter(Boolean).join("\n\n") : text;
}

/** A draft worth rewriting: words, and not a command or a shell line. */
export const enhanceable = (draft: string) => /\p{L}/u.test(draft) && !/^\s*[/!]/.test(draft);
