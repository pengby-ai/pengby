import { createEffect, createSignal, on, onCleanup } from "solid-js";
import type { Terminal } from "@xterm/xterm";
import type { ISearchDecorationOptions, SearchAddon } from "@xterm/addon-search";
import { formatNumber, t } from "./i18n";
import { Icon } from "./icons";
import { composing } from "./text-entry";
import { FIND_LIMIT } from "./terminal-options";

/* What was last looked for, and how, stays for the next terminal it is looked for in. */
const [query, setQuery] = createSignal("");
const [matchCase, setMatchCase] = createSignal(false);

/** A selection worth starting from: some text on one line. */
export function findSelection(selection: string) {
  const text = selection.trim();
  return text && text.length <= 200 && !/[\r\n]/.test(text) ? text : undefined;
}

/**
 * The find bar over a terminal. It starts at the newest match, where the
 * terminal's prompt is; Enter goes on to the next and Shift+Enter to the
 * one before, around the ends. Esc puts the bar away and gives the keyboard
 * back to the terminal, the match left selected so it can be copied.
 */
export function TerminalFind(props: {
  terminal: Terminal;
  search: SearchAddon;
  colors: ISearchDecorationOptions;
  /** Changes each time find is asked for, also with the bar already up. */
  asked: number;
  close: () => void;
}) {
  const [found, setFound] = createSignal<{ index: number; count: number }>();
  let input!: HTMLInputElement;
  const results = props.search.onDidChangeResults(({ resultIndex, resultCount }) =>
    setFound({ index: resultIndex, count: resultCount }),
  );
  onCleanup(() => {
    results.dispose();
    props.search.clearDecorations();
  });
  const options = (incremental = false) => ({
    caseSensitive: matchCase(),
    decorations: props.colors,
    incremental,
  });
  createEffect(
    on([query, matchCase, () => props.colors], ([text]) => {
      // The addon keeps the marks of a search it takes for the same one,
      // also when only the case or the colours changed.
      props.search.clearDecorations();
      if (text) props.search.findPrevious(text, options(true));
      else {
        props.terminal.clearSelection();
        setFound(undefined);
      }
    }),
  );
  createEffect(
    on(
      () => props.asked,
      () => {
        const selected = findSelection(props.terminal.getSelection());
        // The match a search left selected is that search, not a new one.
        if (selected && selected.toLowerCase() !== query().toLowerCase()) setQuery(selected);
        queueMicrotask(() => {
          input.focus({ preventScroll: true });
          input.select();
        });
      },
    ),
  );
  const move = (back: boolean) => {
    if (!query()) return;
    if (back) props.search.findPrevious(query(), options());
    else props.search.findNext(query(), options());
  };
  const status = () => {
    const value = found();
    if (!query() || !value) return "";
    if (!value.count) return t("No matches");
    // Past the limit the addon stops counting, and no longer says which one this is.
    if (value.count >= FIND_LIMIT || value.index < 0) return formatNumber(value.count) + "+";
    return t("{index} of {total}", { index: value.index + 1, total: value.count });
  };
  return (
    <div
      class="terminal-find"
      role="search"
      aria-label={t("Find in this terminal")}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || composing(event)) return;
        event.preventDefault();
        event.stopPropagation();
        props.close();
      }}
    >
      <Icon name="search" size="sm" />
      <input
        ref={input}
        type="text"
        aria-label={t("Find in this terminal")}
        placeholder={t("Find in this terminal")}
        autocomplete="off"
        spellcheck={false}
        value={query()}
        onInput={(event) => setQuery(event.currentTarget.value)}
        onKeyDown={(event) => {
          if (event.key !== "Enter" || composing(event)) return;
          event.preventDefault();
          event.stopPropagation();
          move(event.shiftKey);
        }}
      />
      <span class="terminal-find-count" classList={{ none: !!query() && found()?.count === 0 }} role="status">
        {status()}
      </span>
      <button
        type="button"
        class="icon-button"
        classList={{ active: matchCase() }}
        aria-label={t("Match upper and lower case")}
        title={t("Match upper and lower case")}
        aria-pressed={matchCase()}
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => setMatchCase((value) => !value)}
      >
        <Icon name="match-case" size="sm" />
      </button>
      <span class="terminal-find-rule" aria-hidden="true" />
      <button
        type="button"
        class="icon-button"
        aria-label={t("Previous match")}
        title={t("Previous match")}
        disabled={!found()?.count}
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => move(true)}
      >
        <Icon name="move-up" size="sm" />
      </button>
      <button
        type="button"
        class="icon-button"
        aria-label={t("Next match")}
        title={t("Next match")}
        disabled={!found()?.count}
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => move(false)}
      >
        <Icon name="move-down" size="sm" />
      </button>
      <button
        type="button"
        class="icon-button"
        aria-label={t("Close terminal find")}
        title={t("Close terminal find")}
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => props.close()}
      >
        <Icon name="close" size="sm" />
      </button>
    </div>
  );
}
