import type { useApp } from "./state";
import { focusComposerWhenShown } from "./composer-focus";

/** `text` under what is already written, or alone. */
export const withDraft = (draft: string, text: string) =>
  [draft.trimEnd(), text].filter(Boolean).join("\n\n");

/**
 * Puts a message in the box of the chat on screen, under what is written
 * there. It is the person's to change and send: nothing starts by itself.
 */
export async function fillDraft(app: ReturnType<typeof useApp>, text: string) {
  const key = app.draftKey();
  const chat = app.state.selected;
  const storage = "draft:" + (chat ? (app.project()?.id ?? "") : app.newDraftScope()) + ":" + (chat ?? "");
  const written = app.state.drafts[key] ?? (await window.haarness.storage(storage)) ?? "";
  const merged = withDraft(String(written), text);
  app.set("drafts", key, merged);
  await window.haarness.storage(storage, merged);
  if (app.draftKey() !== key) return;
  app.set("panel", "chat");
  focusComposerWhenShown(document.activeElement ?? document.body, true);
}
