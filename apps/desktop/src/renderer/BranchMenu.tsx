import type { VcsBranch } from "@haarness/sdk";
import { createEffect, createMemo, createSignal, createUniqueId, For, on, onCleanup, Show } from "solid-js";
import { Portal } from "solid-js/web";
import { branchNameProblem, branchRows, plainRefusal, shortBranch, uncommitted } from "./branches";
import { now } from "./clock";
import { errorLine, formatNumber, language, t } from "./i18n";
import { floatingBox } from "./native-area";
import { relativeAge } from "./relative-age";
import { useApp } from "./state";
import { Icon } from "./ui";
import type { Vcs } from "./vcs";
import { openWorktrees } from "./WorktreesDialog";
import "./branch-menu.css";

/**
 * The branch the open project is on, in the title bar. It opens the list of
 * branches: a click switches, and what Git says against it stays in the list.
 */
export function BranchPill(props: { vcs: Vcs }) {
  const app = useApp();
  const id = createUniqueId();
  const [open, setOpen] = createSignal(false);
  const [query, setQuery] = createSignal("");
  const [cursor, setCursor] = createSignal("");
  /** The name being typed for a new branch; absent while the list shows. */
  const [naming, setNaming] = createSignal<string>();
  const [problem, setProblem] = createSignal("");
  /** The branch being switched to, or `true` while the remotes are asked. */
  const [busy, setBusy] = createSignal<string>();
  const [position, setPosition] = createSignal({ left: 0, top: 0 });
  const listing = () => props.vcs.branches();
  const current = () => listing()?.current ?? listing()?.commit?.slice(0, 8) ?? "";
  const rows = createMemo(() => branchRows(listing(), query()));
  const drawn = () => [...rows().local, ...rows().remote];
  const activeId = () => {
    const index = drawn().findIndex((branch) => branch.name === cursor());
    return index < 0 ? undefined : `${id}-${index}`;
  };
  let trigger!: HTMLButtonElement, popup!: HTMLDivElement, search: HTMLInputElement | undefined;

  const close = (focus = false) => {
    setOpen(false);
    if (focus && trigger.isConnected) trigger.focus({ preventScroll: true });
  };
  const show = () => {
    setQuery("");
    setNaming(undefined);
    setProblem("");
    setCursor(listing()?.current ?? "");
    setOpen(true);
    void props.vcs.readBranches().catch((error) => setProblem(plainRefusal(errorLine(error))));
  };
  const reveal = () =>
    queueMicrotask(() => document.getElementById(activeId() ?? "")?.scrollIntoView({ block: "nearest" }));
  async function change(name: string, create = false) {
    if (busy()) return;
    setBusy(name);
    setProblem("");
    try {
      await props.vcs.checkout({ branch: name, ...(create ? { create: true } : {}) });
      close(true);
    } catch (error) {
      setProblem(plainRefusal(errorLine(error)));
    } finally {
      setBusy(undefined);
    }
  }
  const pick = (branch: VcsBranch | undefined) => {
    if (!branch) return;
    if (branch.current) return close(true);
    void change(branch.name);
  };
  const startNaming = () => {
    setProblem("");
    const typed = query().trim().replace(/\s+/g, "-");
    setNaming(drawn().some((branch) => branch.name === typed) ? "" : typed);
  };
  const wrongName = () => branchNameProblem(naming()?.trim() ?? "", listing());
  const create = () => {
    const name = naming()?.trim();
    if (name && !branchNameProblem(name, listing())) void change(name, true);
  };
  createEffect(
    on(open, (visible) => {
      if (!visible) return;
      const place = () => {
        if (!popup) return;
        const anchor = trigger.getBoundingClientRect(), box = popup.getBoundingClientRect();
        const rtl = getComputedStyle(trigger).direction === "rtl";
        setPosition({
          left: rtl ? Math.max(8, anchor.right - box.width) : floatingBox(anchor, box.width).left,
          top: anchor.bottom + 6,
        });
      };
      const outside = (event: Event) => {
        if (!popup?.contains(event.target as Node) && !trigger.contains(event.target as Node)) close();
      };
      const observer = new ResizeObserver(place);
      queueMicrotask(() => {
        if (!open()) return;
        place();
        observer.observe(popup);
        search?.focus({ preventScroll: true });
        reveal();
      });
      document.addEventListener("pointerdown", outside);
      document.addEventListener("focusin", outside);
      window.addEventListener("resize", place);
      onCleanup(() => {
        observer.disconnect();
        document.removeEventListener("pointerdown", outside);
        document.removeEventListener("focusin", outside);
        window.removeEventListener("resize", place);
      });
    }),
  );
  const Row = (row: { branch: VcsBranch; index: number }) => (
    <div
      id={`${id}-${row.index}`}
      role="option"
      aria-selected={row.branch.current}
      aria-disabled={!!busy()}
      class="branch-option"
      classList={{ highlighted: cursor() === row.branch.name }}
      title={row.branch.subject}
      onPointerMove={() => setCursor(row.branch.name)}
      onPointerDown={(event) => event.preventDefault()}
      onClick={() => pick(row.branch)}
    >
      <span class="branch-mark" aria-hidden="true">
        <Show when={busy() === row.branch.name} fallback={<Show when={row.branch.current}><Icon name="check" size="sm" /></Show>}>
          <span class="spinner" />
        </Show>
      </span>
      <span class="branch-name" dir="ltr">{row.branch.remote ? shortBranch(row.branch) : row.branch.name}</span>
      <small>
        {row.branch.worktree && !row.branch.current
          ? t("in another worktree")
          : row.branch.committedAt
            ? relativeAge(row.branch.committedAt, now(), language(), t("now"))
            : ""}
      </small>
    </div>
  );
  return (
    <Show when={props.vcs.offered() && listing()?.repository && current()}>
      <button
        ref={trigger}
        type="button"
        class="branch-pill"
        aria-label={t("Branch: {name}", { name: current() })}
        aria-haspopup="dialog"
        aria-expanded={open()}
        aria-controls={open() ? id : undefined}
        title={listing()?.current ? current() : t("No branch: commit {commit}", { commit: current() })}
        onClick={() => (open() ? close(true) : show())}
      >
        <Icon name="branch" size="xs" />
        <span dir="ltr">{current()}</span>
        <Icon name="down" size="xs" class="branch-caret" />
      </button>
      <Show when={open()}>
        <Portal>
          <div
            ref={popup}
            id={id}
            class="project-popover branch-popover"
            role="dialog"
            aria-label={t("Switch to another branch")}
            style={{ left: position().left + "px", top: position().top + "px" }}
            onKeyDown={(event) => {
              if (event.key !== "Escape") return;
              event.preventDefault();
              event.stopPropagation();
              if (naming() === undefined) return close(true);
              setNaming(undefined);
              setProblem("");
              queueMicrotask(() => search?.focus());
            }}
          >
            <Show
              when={naming() === undefined}
              fallback={
                <form
                  class="branch-new"
                  onSubmit={(event) => {
                    event.preventDefault();
                    create();
                  }}
                >
                  <label for={id + "-name"}>{t("New branch from {name}", { name: current() })}</label>
                  <input
                    id={id + "-name"}
                    ref={(element) => queueMicrotask(() => element.focus())}
                    dir="ltr"
                    autocomplete="off"
                    spellcheck={false}
                    maxLength={250}
                    placeholder={t("Branch name")}
                    value={naming()}
                    onInput={(event) => {
                      setNaming(event.currentTarget.value);
                      setProblem("");
                    }}
                  />
                  <Show when={wrongName()}>{(said) => <p class="branch-note">{t(said())}</p>}</Show>
                  <div class="branch-new-actions">
                    <button type="button" onClick={() => setNaming(undefined)}>{t("Cancel")}</button>
                    <button
                      type="submit"
                      class="primary"
                      disabled={!!busy() || !naming()?.trim() || !!wrongName()}
                    >
                      {busy() ? t("Creating…") : t("Create branch")}
                    </button>
                  </div>
                </form>
              }
            >
              <div class="project-picker-search">
                <Icon name="search" size="md" />
                <input
                  ref={search}
                  role="combobox"
                  aria-label={t("Find a branch")}
                  placeholder={t("Find a branch")}
                  autocomplete="off"
                  spellcheck={false}
                  aria-expanded="true"
                  aria-autocomplete="list"
                  aria-controls={id + "-list"}
                  aria-activedescendant={activeId()}
                  value={query()}
                  onInput={(event) => {
                    setQuery(event.currentTarget.value);
                    setCursor(drawn()[0]?.name ?? "");
                    reveal();
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      event.preventDefault();
                      return pick(drawn().find((branch) => branch.name === cursor()));
                    }
                    if (!["ArrowDown", "ArrowUp"].includes(event.key)) return;
                    event.preventDefault();
                    const values = drawn();
                    if (!values.length) return;
                    const at = values.findIndex((branch) => branch.name === cursor());
                    const next = (at + (event.key === "ArrowDown" ? 1 : -1) + values.length) % values.length;
                    setCursor(values[next].name);
                    reveal();
                  }}
                />
                <button
                  type="button"
                  class="icon-button branch-fetch"
                  classList={{ fetching: !!listing()?.fetching }}
                  aria-label={t("Fetch from remotes")}
                  title={t("Fetch from remotes")}
                  disabled={!!listing()?.fetching}
                  onClick={() => {
                    setProblem("");
                    void props.vcs.readBranches(true).catch((error) => setProblem(plainRefusal(errorLine(error))));
                  }}
                >
                  <Icon name="refresh" size="sm" />
                </button>
              </div>
              <div id={id + "-list"} role="listbox" aria-label={t("Branches")} class="branch-list">
                <Show when={rows().local.length}>
                  <div role="group" aria-label={t("Local")}>
                    <div class="branch-heading" aria-hidden="true">{t("Local")}</div>
                    <For each={rows().local}>{(branch, index) => <Row branch={branch} index={index()} />}</For>
                  </div>
                </Show>
                <Show when={rows().remote.length}>
                  <div role="group" aria-label={t("Remote")}>
                    <div class="branch-heading" aria-hidden="true">{t("Remote")}</div>
                    <For each={rows().remote}>
                      {(branch, index) => <Row branch={branch} index={rows().local.length + index()} />}
                    </For>
                  </div>
                </Show>
                <Show when={!drawn().length}>
                  <p class="branch-note" role="status">{t("No branch has this name.")}</p>
                </Show>
                <Show when={rows().more}>
                  <p class="branch-note">{t("{count} more. Type to find one.", { count: formatNumber(rows().more) })}</p>
                </Show>
              </div>
            </Show>
            <Show when={problem() || listing()?.fetchError}>
              <p class="branch-problem" role="alert">{problem() || listing()?.fetchError}</p>
            </Show>
            <Show when={naming() === undefined}>
              <Show when={uncommitted(listing()) && !problem()}>
                <p class="branch-note branch-dirty">
                  {uncommitted(listing()) === 1
                    ? t("1 file is not committed yet.")
                    : t("{count} files are not committed yet.", { count: formatNumber(uncommitted(listing())) })}
                </p>
              </Show>
              <div class="project-picker-actions branch-actions">
                <button type="button" onClick={startNaming}>
                  <Icon name="plus" size="sm" />
                  {t("Create branch…")}
                </button>
                <Show when={!app.state.connection?.remote && app.currentProject()?.git}>
                  <button
                    type="button"
                    onClick={() => {
                      const project = app.currentProject()?.id;
                      close();
                      if (project) openWorktrees(project);
                    }}
                  >
                    <Icon name="layers" size="sm" />
                    {t("Manage worktrees…")}
                  </button>
                </Show>
              </div>
            </Show>
          </div>
        </Portal>
      </Show>
    </Show>
  );
}
