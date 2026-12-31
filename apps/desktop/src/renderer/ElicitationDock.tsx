import { For, Match, Show, Switch, createSignal, createUniqueId, onCleanup, type JSX } from "solid-js";
import type * as T from "@haarness/sdk";
import { splitAround, t } from "./i18n";
import { useApp } from "./state";
import { Button, Icon } from "./ui";
import { Select } from "./Select";
import { chatTitle } from "./chat-title";
import { composing } from "./text-entry";
import { cardKeyboard } from "./card-keyboard";
import {
  checkedField,
  checkedForm,
  elicitationDraft,
  elicitationGone,
  forgetElicitation,
  MISSING,
  pageOrigin,
  type Entry,
  type Problem,
} from "./elicitation";
import "./elicitation.css";

/** A text field for a value of this kind, on one line. */
const lineTypes: Record<string, string> = { date: "date", "date-time": "datetime-local" };
const keyboards: Record<string, "email" | "url"> = { email: "email", uri: "url" };

/**
 * What an MCP server asks the person for while one of its tools runs: a short
 * form, or a page to open. It docks where a question does, so the chat stays
 * readable, and only its own buttons (or Cmd/Ctrl+Enter) send anything.
 */
export function ElicitationDock(props: {
  asked: T.PendingElicitationInfo;
  /** How many requests wait in this chat, this one included. */
  queued: number;
  /** The keyboard came into the card or left it: while it is there, nothing
   * else takes the card's place. */
  onHold: (held: boolean) => void;
}) {
  const app = useApp();
  // One card is one request: the list these come from may be replaced.
  const asked = props.asked;
  const connection = app.state.connection?.id ?? "";
  const [draft, setDraft] = elicitationDraft(connection, asked);
  const [problems, setProblems] = createSignal<Record<number, Problem>>({});
  const [sent, setSent] = createSignal(false);
  const [leaving, setLeaving] = createSignal(false);
  const [opening, setOpening] = createSignal<"failed">();
  const id = createUniqueId();
  const form = asked.request.mode === "form" ? asked.request : undefined;
  const page = asked.request.mode === "url" ? asked.request : undefined;
  const fields = form?.fields ?? [];
  const origin = page && pageOrigin(page.url);
  let dock!: HTMLFormElement;

  /** The request went away without an answer from here. */
  const cut = () =>
    !sent() &&
    app.state.connection?.id === connection &&
    !app.state.elicitations.some((item) => item.id === asked.id);
  const holdKeyboard = cardKeyboard(() => dock, cut);
  onCleanup(() => {
    props.onHold(false);
    if (cut() && draft.touched)
      app.notify(t("{server} no longer needs your input", { server: asked.serverName }), "blocked");
  });

  const send = (reply: T.ElicitationReply) => {
    if (sent()) return;
    setSent(true);
    setLeaving(false);
    void app.run(async () => {
      try {
        await app.api("replyElicitation", asked.id, reply);
        forgetElicitation(asked.id);
      } catch (error) {
        if (!elicitationGone(error)) {
          setSent(false);
          throw error;
        }
        app.notify(t("{server} no longer needs your input", { server: asked.serverName }), "blocked");
      }
      await app.refresh();
    });
  };
  const control = (index: number) => {
    const field = dock.querySelector<HTMLElement>(`[data-field="${index}"]`);
    return field instanceof HTMLDivElement ? field.querySelector<HTMLElement>("button") : field;
  };
  const submit = () => {
    if (sent()) return;
    if (!form) return send({ action: "accept" });
    const { content, problems } = checkedForm(fields, draft.entries);
    setProblems(problems);
    const first = Object.keys(problems)[0];
    if (first === undefined) return send({ action: "accept", content });
    const field = control(Number(first));
    field?.focus({ preventScroll: true });
    field?.closest(".elicitation-field")?.scrollIntoView({ block: "nearest" });
  };
  const open = async () => {
    if (!page || !origin) return;
    setOpening(undefined);
    try {
      await window.haarness.openExternal(page.url);
      setDraft("opened", true);
    } catch {
      setOpening("failed");
    }
  };
  const change = (index: number, entry: Entry) => {
    setDraft("entries", index, entry);
    setDraft("touched", true);
    if (problems()[index]) setProblems(({ [index]: _, ...others }) => others);
  };
  /** A field left with a value says what is wrong with it; one still blank
   * waits for Submit. */
  const left = (index: number) => {
    const field = fields[index];
    if (!field) return;
    const { problem } = checkedField(field, draft.entries[index]);
    if (problem && problem !== MISSING) setProblems((all) => ({ ...all, [index]: problem }));
  };
  const problemText = (index: number) => {
    const problem = problems()[index];
    return problem && t(problem.text, problem.count === undefined ? undefined : { count: problem.count });
  };
  const keydown = (event: KeyboardEvent) => {
    // The card with the keyboard only because nothing else had it binds no key.
    if (event.defaultPrevented || composing(event) || event.target === dock) return;
    const bare = !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey;
    if (event.key === "Escape" && bare) {
      event.preventDefault();
      event.stopPropagation();
      if (event.repeat) return;
      if (draft.touched && !leaving()) setLeaving(true);
      else send({ action: "cancel" });
      return;
    }
    if (!["Shift", "Control", "Alt", "Meta"].includes(event.key)) setLeaving(false);
    if (event.key !== "Enter") return;
    if ((event.metaKey || event.ctrlKey) && !event.altKey && !event.shiftKey) {
      event.preventDefault();
      if (event.repeat) return;
      if (page && !draft.opened) void open();
      else submit();
      return;
    }
    // Enter in a field goes on to the next, and sends from the last: a form is
    // never sent with fields nobody has seen.
    if (!(event.target instanceof HTMLInputElement) || !bare) return;
    event.preventDefault();
    if (event.repeat) return;
    const at = Number(event.target.closest<HTMLElement>("[data-place]")?.dataset.place);
    if (at < fields.length - 1) control(at + 1)?.focus();
    else submit();
  };
  const label = (field: T.ElicitationField) => field.title?.trim() || field.name;
  const agent = () => {
    if (asked.threadId === app.state.selected) return "";
    return app.state.threads.find((thread) => thread.id === asked.threadId)?.title?.trim() ?? "";
  };

  const Field = (field: T.ElicitationField, index: number): JSX.Element => {
    const input = field.input;
    const key = `${id}-${index}`;
    const about = () =>
      [field.description && `${key}-about`, problems()[index] && `${key}-problem`].filter(Boolean).join(" ") || undefined;
    const common = {
      id: key,
      "data-field": index,
      get "aria-describedby"() {
        return about();
      },
      get "aria-invalid"() {
        return problems()[index] ? true : undefined;
      },
      "aria-required": field.required,
      get disabled() {
        return sent();
      },
      onBlur: () => left(index),
    } as const;
    const [shown, setShown] = createSignal(false);
    const options = input.type === "choice" || input.type === "choices" ? (input.options ?? []) : [];
    const short =
      input.type === "number" || input.type === "choice" || (input.type === "text" && !!lineTypes[input.format ?? ""]);
    const group = input.type === "choices" && options.length > 0;
    const name = () => (
      <>
        <bdi>{label(field)}</bdi>
        <Show when={field.required && input.type !== "toggle"}>
          <span class="elicitation-required" title={t("Required")} aria-hidden="true">
            *
          </span>
        </Show>
      </>
    );
    const described = () => (
      <Show when={field.description}>
        <small id={`${key}-about`}>{field.description}</small>
      </Show>
    );
    return (
      <div
        class="elicitation-field"
        classList={{ short, invalid: !!problems()[index] }}
        data-place={index}
        role={group ? "group" : undefined}
        aria-labelledby={group ? `${key}-name` : undefined}
        aria-describedby={group ? about() : undefined}
      >
        <Show
          when={input.type !== "toggle"}
          fallback={
            <label class="elicitation-tick">
              <input
                {...common}
                type="checkbox"
                checked={draft.entries[index] === true}
                onChange={(event) => change(index, event.currentTarget.checked)}
              />
              <span>
                {name()}
                {described()}
              </span>
            </label>
          }
        >
          <Show when={!group} fallback={<span class="elicitation-name" id={`${key}-name`}>{name()}</span>}>
            <label class="elicitation-name" for={key}>
              {name()}
            </label>
          </Show>
          <Switch
            fallback={
              <div class="elicitation-line">
                <input
                  {...common}
                  type={
                    field.secret && !shown()
                      ? "password"
                      : (input.type === "text" && lineTypes[input.format ?? ""]) || "text"
                  }
                  step={input.type === "text" && input.format === "date-time" ? 1 : undefined}
                  inputmode={
                    input.type === "number"
                      ? input.integer
                        ? "numeric"
                        : "decimal"
                      : input.type === "text"
                        ? keyboards[input.format ?? ""]
                        : undefined
                  }
                  dir={input.type === "text" && !input.format && !field.secret ? "auto" : "ltr"}
                  autocomplete="off"
                  autocapitalize="off"
                  spellcheck={false}
                  // Set once: a date half typed reads as empty, and writing
                  // that back would clear what is there.
                  ref={(element) => {
                    element.value = String(draft.entries[index] ?? "");
                  }}
                  onInput={(event) => {
                    const box = event.currentTarget;
                    change(index, box.value || (box.validity.badInput ? "?" : ""));
                  }}
                />
                <Show when={field.secret}>
                  <Button
                    icon={shown() ? "eye-off" : "eye"}
                    label={shown() ? t("Hide password") : t("Show password")}
                    onClick={() => setShown(!shown())}
                  />
                </Show>
              </div>
            }
          >
            <Match when={input.type === "choice"}>
              <div
                class="elicitation-select"
                data-field={index}
                data-empty={draft.entries[index] === null ? "" : undefined}
              >
                <Select
                  aria-label={[label(field), problemText(index)].filter(Boolean).join(". ")}
                  disabled={sent()}
                  value={draft.entries[index] === null ? "" : String(draft.entries[index])}
                  options={[
                    ...(field.required && draft.entries[index] !== null
                      ? []
                      : [{ value: "", label: t("Choose one"), disabled: field.required }]),
                    ...options.map((option, at) => ({ value: String(at), label: option.label })),
                  ]}
                  onChange={(value) => change(index, value === "" ? null : Number(value))}
                />
              </div>
            </Match>
            <Match when={group}>
              <div class="elicitation-picks">
                <For each={options}>
                  {(option, at) => {
                    const picked = () => (draft.entries[index] as number[]) ?? [];
                    return (
                      <label class="elicitation-tick">
                        <input
                          type="checkbox"
                          data-field={at() === 0 ? index : undefined}
                          disabled={sent()}
                          checked={picked().includes(at())}
                          onChange={(event) =>
                            change(
                              index,
                              event.currentTarget.checked
                                ? [...picked(), at()]
                                : picked().filter((item) => item !== at()),
                            )
                          }
                        />
                        <bdi>{option.label}</bdi>
                      </label>
                    );
                  }}
                </For>
              </div>
            </Match>
            <Match when={input.type === "choices"}>
              <textarea
                {...common}
                rows={3}
                dir="auto"
                spellcheck={false}
                placeholder={t("One per line")}
                value={String(draft.entries[index] ?? "")}
                onInput={(event) => change(index, event.currentTarget.value)}
              />
            </Match>
          </Switch>
        </Show>
        <Show when={problems()[index]}>
          <p class="elicitation-problem" id={`${key}-problem`}>
            {problemText(index)}
          </p>
        </Show>
        <Show when={input.type !== "toggle"}>{described()}</Show>
      </div>
    );
  };

  return (
    <form
      ref={(element) => {
        dock = element;
        holdKeyboard(element);
      }}
      class="prompt-dock question elicitation"
      tabindex="-1"
      autocomplete="off"
      noValidate
      aria-label={t("{server} needs your input", { server: asked.serverName })}
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
      onKeyDown={keydown}
      onFocusIn={(event) => props.onHold(event.target !== dock)}
      onFocusOut={(event) => {
        const next = event.relatedTarget;
        if (next instanceof Element && !dock.contains(next) && !next.closest(".select-popover")) props.onHold(false);
      }}
    >
      <header class="prompt-head">
        <Icon name="plugin" size="sm" />
        <strong class="prompt-title">
          {splitAround(t("{server} needs your input"), () => <bdi>{asked.serverName}</bdi>, "{server}")}
        </strong>
        <Show when={agent()}>
          {(title) => (
            <span class="prompt-agent" title={title()}>
              <Icon name="agents" size="xs" />
              <bdi>{chatTitle(title())}</bdi>
            </span>
          )}
        </Show>
        <Show when={props.queued > 1}>
          <span class="prompt-count">{t("{index} of {total}", { index: 1, total: props.queued })}</span>
        </Show>
      </header>
      <Show when={asked.message.trim()}>
        <p class="elicitation-message" dir="auto">
          {asked.message.trim()}
        </p>
      </Show>
      <Show when={fields.length}>
        <div class="elicitation-fields">{fields.map(Field)}</div>
      </Show>
      <Show when={page}>
        {(page) => (
          <div class="elicitation-page">
            <p class="elicitation-origin">
              {splitAround(
                t("Opens {origin} in your browser"),
                () => (
                  <strong dir="ltr">{origin ?? page().origin}</strong>
                ),
                "{origin}",
              )}
            </p>
            <div class="elicitation-address">
              <code dir="ltr">{page().url}</code>
              <Button
                icon="copy"
                label={t("Copy link")}
                onClick={() =>
                  void app.run(async () => {
                    await navigator.clipboard.writeText(page().url);
                    app.notify(t("Link copied"));
                  })
                }
              />
            </div>
          </div>
        )}
      </Show>
      <footer class="prompt-actions">
        <span class="elicitation-note" role="status">
          {leaving()
            ? t("Press Esc again to cancel. What you filled in will be lost.")
            : opening()
              ? t("The browser did not open. Copy the link instead.")
              : page && draft.opened
                ? t("Finish in your browser, then continue")
                : ""}
        </span>
        <button type="button" disabled={sent()} onClick={() => send({ action: "cancel" })}>
          {t("Cancel")}
        </button>
        <button type="button" disabled={sent()} onClick={() => send({ action: "decline" })}>
          {t("Decline")}
        </button>
        <Show
          when={page}
          fallback={
            <button type="submit" class="primary" disabled={sent()}>
              {fields.length ? t("Submit") : t("Continue")}
            </button>
          }
        >
          <button
            type="button"
            classList={{ primary: !draft.opened }}
            disabled={sent() || !origin}
            onClick={() => void open()}
          >
            {t("Open link")}
          </button>
          <button type="button" classList={{ primary: draft.opened }} disabled={sent()} onClick={submit}>
            {t("Continue")}
          </button>
        </Show>
      </footer>
    </form>
  );
}
