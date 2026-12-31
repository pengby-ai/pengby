import { Show, createMemo, createResource, createSignal } from "solid-js";
import type * as T from "@haarness/sdk";
import { chatMarkdown, exportName, sizeText } from "./chat-export";
import { chatTitle } from "./chat-title";
import { errorTextLine, errorText } from "./error-text";
import { FormDialog } from "./FormDialog";
import { language, t } from "./i18n";
import { useApp } from "./state";
import "./export-chat.css";

type Format = "markdown" | "archive";

/** Saves a chat as a file: to read, or to open in another Pengby. */
export function ExportChat(props: { connection: string; chat: { id: string; title: string }; close: () => void }) {
  const app = useApp();
  const connection = props.connection;
  const [format, setFormat] = createSignal<Format>("markdown");
  const [tools, setTools] = createSignal(false);
  const [redact, setRedact] = createSignal(false);
  // Each of the two is asked for once: the other choices only change how it is written.
  const kept = new Map<boolean, Promise<T.SessionArchive>>();
  // A plain `false` would ask for nothing at all.
  const [archive] = createResource(() => ({ sanitize: redact() }), ({ sanitize }) => {
    let asked = kept.get(sanitize);
    if (!asked) {
      asked = window.haarness.api<T.SessionArchive>(connection, "exportSessionArchive", [props.chat.id, { sanitize }]);
      kept.set(sanitize, asked);
      asked.catch(() => kept.delete(sanitize));
    }
    return asked;
  });
  const file = createMemo(() => {
    if (archive.error || archive.loading) return undefined;
    const value = archive();
    if (!value) return undefined;
    const date = (time: Date) => new Intl.DateTimeFormat(language(), { dateStyle: "long", timeStyle: "short" }).format(time);
    const text =
      format() === "archive"
        ? JSON.stringify(value, null, 2) + "\n"
        : chatMarkdown(
            value,
            {
              you: t("You"),
              agent: "Pengby",
              exported: (when) => t("Exported from Pengby on {date}", { date: when }),
              tool: (name) => t("Tool: {name}", { name }),
              failed: (name) => t("{name} returned an error", { name }),
              attachments: (count) => (count === 1 ? t("1 attachment") : t("{count} attachments", { count })),
              plan: t("Plan"),
              summary: t("Earlier messages were summarized here"),
              subagent: (title) => t("Subagent chat: {title}", { title }),
            },
            { tools: tools(), date: date(new Date(value.exportedAt)) },
          );
    return { text, bytes: new TextEncoder().encode(text).length };
  });
  const name = () => exportName(chatTitle(props.chat.title), format() === "markdown" ? "md" : "json");
  const choice = (value: Format, title: string, note: string) => (
    <label class="export-format" data-chosen={format() === value ? "" : undefined}>
      <input type="radio" name="format" value={value} checked={format() === value} onChange={() => setFormat(value)} />
      <span>
        <strong>{title}</strong>
        <small>{note}</small>
      </span>
    </label>
  );
  return (
    <FormDialog
      class="export-dialog"
      title={t("Export chat")}
      submit={t("Save…")}
      submitDisabled={!file()}
      save={async () => {
        // Drawn again meanwhile (a choice just changed): nothing to write yet.
        const made = file();
        if (made && (await window.haarness.save(name(), made.text))) app.notify(t("Chat exported"));
        // Closed without a place chosen: the choices stay as they are.
        else throw new DOMException("cancelled", "AbortError");
      }}
      close={props.close}
    >
      {() => (
        <>
          <div class="export-formats" role="radiogroup" aria-label={t("Format")}>
            {choice("markdown", t("Markdown"), t("To read, print or share"))}
            {choice("archive", t("Chat archive"), t("To open in Pengby again, on any computer"))}
          </div>
          <Show when={format() === "markdown"}>
            <label class="export-option">
              <span>
                {t("Include what tools did")}
                <small>{t("Commands, files and subagents, not only the messages")}</small>
              </span>
              <input type="checkbox" role="switch" checked={tools()} onChange={(event) => setTools(event.currentTarget.checked)} />
            </label>
          </Show>
          <label class="export-option">
            <span>
              {t("Redact")}
              <small>{t("Keeps the outline only: every message, file and result becomes a placeholder")}</small>
            </span>
            <input type="checkbox" role="switch" checked={redact()} onChange={(event) => setRedact(event.currentTarget.checked)} />
          </label>
          <p class="export-file" role="status">
            <Show
              when={!archive.error}
              fallback={<span class="export-failed">{errorTextLine(errorText(archive.error))}</span>}
            >
              <span dir="auto">{name()}</span>
              <Show when={file()} fallback={<span>{t("Preparing…")}</span>}>
                {(made) => <span>{sizeText(made().bytes, language())}</span>}
              </Show>
            </Show>
          </p>
          <Show when={!redact()}>
            <p class="muted export-note">{t("The file holds the chat as it is, with any secrets in it. Look before you share it.")}</p>
          </Show>
        </>
      )}
    </FormDialog>
  );
}
