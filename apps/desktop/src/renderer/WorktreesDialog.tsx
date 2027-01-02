import type { WorkspaceBranchResponse } from "@haarness/sdk";
import { createEffect, createMemo, createSignal, For, on, Show } from "solid-js";
import { isWorktree, primaryLocation, type DesktopProject } from "../projects";
import type { Recent } from "../shared";
import { plainRefusal } from "./branches";
import { FormDialog } from "./FormDialog";
import { errorLine, formatNumber, t } from "./i18n";
import { Kept } from "./keyed-rows";
import { PathText } from "./SettingRow";
import { useApp } from "./state";
import { confirm, Icon } from "./ui";
import { WORKTREE_BRANCH } from "./worktree-branch";
import { relativePath, worktreeSafety, type WorktreeSafety } from "./worktree-status";
import { createWorktree, dropWorktree, removeWorktree } from "./worktrees";
import "./worktrees.css";

/** The project whose worktrees are on screen. */
const [managed, setManaged] = createSignal("");
export const openWorktrees = (project: string) => setManaged(project);

/** Every worktree of a project: what is in it, and what can go. */
export function WorktreesDialog(props: { changed: () => void }) {
  const app = useApp();
  const project = () => app.projects().find((item) => item.id === managed());
  return <Kept when={project()}>{(item) => <Worktrees project={item()} changed={props.changed} close={() => setManaged("")} />}</Kept>;
}

/** What a worktree is called, also once its checkout is no longer known. */
const nameOf = (location: Recent) => location.checkout?.name ?? location.label;

function Worktrees(props: { project: DesktopProject; changed: () => void; close: () => void }) {
  const app = useApp();
  const [told, setTold] = createSignal<Record<string, WorkspaceBranchResponse | undefined>>({});
  const [reading, setReading] = createSignal(true);
  const [removing, setRemoving] = createSignal<string>();
  const [problem, setProblem] = createSignal("");
  const locations = () => props.project.locations.filter(isWorktree);
  const answered = (location: Recent) => told()[location.checkout?.id ?? ""];
  const safety = (location: Recent) => worktreeSafety(location, answered(location));
  /** Chats that run in it, or wait for an answer: it is in use. */
  const active = createMemo(() => {
    const busy = new Map<string, number>();
    for (const row of app.conversations(props.project.id))
      if (!row.thread.isSubagent && (row.running || row.waiting || row.background))
        busy.set(row.location.id, (busy.get(row.location.id) ?? 0) + 1);
    return busy;
  });
  const spare = () => locations().filter((location) => safety(location).kind === "safe" && !active().get(location.id));

  let reads = 0;
  // Worktrees are also made in a terminal and by agents: which there are is
  // looked up as the list opens. What is known shows should that fail.
  const known = primaryLocation(props.project).remote ? undefined : app.refreshProjects().catch(() => {});
  async function read() {
    const mine = ++reads;
    setReading(true);
    try {
      const [root] = await Promise.all([app.projectConnection(primaryLocation(props.project).id), known]);
      if (!root?.info.capabilities.includes(WORKTREE_BRANCH)) return;
      const waiting = locations().flatMap(({ checkout }) => (checkout?.managed && checkout.exists ? [checkout.id] : []));
      // A few at a time: each asks Git to look through a whole checkout.
      await Promise.all(
        Array.from({ length: 4 }, async () => {
          for (let id = waiting.shift(); id; id = waiting.shift()) {
            const read = id;
            const answer = await window.haarness.api<WorkspaceBranchResponse>(root.id, "workspaceBranch", [read]).catch(() => undefined);
            setTold((known) => ({ ...known, [read]: answer }));
          }
        }),
      );
    } catch (error) {
      setProblem(plainRefusal(errorLine(error)));
    } finally {
      if (mine === reads) setReading(false);
    }
  }
  // One made elsewhere shows up while the list is open: it is looked at too.
  createEffect(on(() => locations().map((location) => location.id).join("\n"), () => void read()));
  /** What is in it now, asked again before anything goes: an agent may have
   * written there since the list was read. */
  async function look(location: Recent) {
    if (!location.checkout?.managed || !location.checkout.exists) return safety(location);
    const root = await app.projectConnection(primaryLocation(props.project).id);
    const id = location.checkout.id;
    if (root?.info.capabilities.includes(WORKTREE_BRANCH)) {
      const answer = await window.haarness.api<WorkspaceBranchResponse>(root.id, "workspaceBranch", [id]);
      setTold((known) => ({ ...known, [id]: answer }));
    }
    return safety(location);
  }

  async function run(key: string, task: () => Promise<unknown>) {
    if (removing()) return;
    setRemoving(key);
    setProblem("");
    try {
      await task();
    } catch (error) {
      setProblem(plainRefusal(errorLine(error)));
    } finally {
      setRemoving(undefined);
      void read();
      // The title bar's list says which branches a worktree holds.
      props.changed();
    }
  }
  /** Nothing is lost, so nothing is asked. The server looks once more. */
  const removeSafe = (location: Recent, state: WorktreeSafety) =>
    dropWorktree(app, props.project, location, { confirm: true, ...(state.kind === "safe" && state.branch ? { deleteBranch: true } : {}) });
  const remove = (location: Recent) =>
    run(location.id, async () => {
      const state = await look(location);
      if (state.kind === "safe") {
        await removeSafe(location, state);
        return app.notify(t("Worktree removed."));
      }
      if (state.kind === "unmerged" && !state.branch) {
        // On no branch: with the folder go the commits only it knows.
        const sure = await confirm(
          t("Lose commits on no branch?"),
          state.commits === 1
            ? t("“{name}” has 1 commit that is on no branch. Create a branch there first to keep it.", { name: nameOf(location) })
            : t("“{name}” has {count} commits that are on no branch. Create a branch there first to keep them.", {
                name: nameOf(location),
                count: formatNumber(state.commits),
              }),
          { submit: t("Remove anyway"), danger: true },
        );
        if (sure && (await dropWorktree(app, props.project, location))) app.notify(t("Worktree removed."));
        return;
      }
      if (state.kind !== "dirty") return removeWorktree(app, props.project, location);
      const sure = await confirm(
        t("Discard uncommitted work?"),
        state.files === 1
          ? t("“{name}” has 1 file that was never committed. Removing the worktree deletes it for good.", { name: nameOf(location) })
          : t("“{name}” has {count} files that were never committed. Removing the worktree deletes them for good.", {
              name: nameOf(location),
              count: formatNumber(state.files),
            }),
        { submit: t("Discard and remove"), danger: true },
      );
      if (!sure) return;
      if (await dropWorktree(app, props.project, location, { confirm: true, discardChanges: true }))
        app.notify(t("Worktree removed."));
    });
  const removeSpare = () =>
    run("all", async () => {
      const list = spare();
      const sure = await confirm(
        t("Remove {count} worktrees?", { count: formatNumber(list.length) }),
        t("Everything in them is committed and on another branch, so nothing is lost."),
        { submit: t("Remove worktrees"), danger: true, list: list.map((location) => ({ text: nameOf(location) })) },
      );
      if (!sure) return;
      for (const location of list) await removeSafe(location, safety(location));
      app.notify(t("{count} worktrees removed.", { count: formatNumber(list.length) }));
    });

  return (
    <FormDialog
      class="worktrees-dialog"
      title={t("Worktrees")}
      description={t("Separate checkouts of {name}.", { name: props.project.label })}
      close={props.close}
      save={async () => {}}
    >
      {() => (
        <>
          <Show
            when={locations().length}
            fallback={
              <div class="worktrees-empty">
                <Icon name="layers" size="xl" />
                <p>{t("No worktrees yet")}</p>
                <small>{t("A worktree gives a chat its own copy of the project, on its own branch.")}</small>
              </div>
            }
          >
            <ul class="worktrees-list">
              <For each={locations()}>
                {(location) => {
                  const state = () => safety(location);
                  const working = () => active().get(location.id) ?? 0;
                  return (
                    <li class="worktrees-row" aria-label={nameOf(location)}>
                      <div class="worktrees-about">
                        <strong>{nameOf(location)}</strong>
                        <small>
                          <Show when={location.checkout?.branch}>
                            <span class="worktrees-branch" dir="ltr">
                              <Icon name="branch" size="xs" />
                              {location.checkout?.branch}
                            </span>
                          </Show>
                          <span class="worktrees-path" title={location.workspace}>
                            <PathText path={relativePath(props.project.root, location.workspace)} />
                          </span>
                        </small>
                      </div>
                      <div class="worktrees-state">
                        <Show when={working()}>
                          <span class="worktrees-badge active">
                            <span class="session-status running" aria-hidden="true" />
                            {working() === 1 ? t("1 active chat") : t("{count} active chats", { count: formatNumber(working()) })}
                          </span>
                        </Show>
                        <Badges state={state()} reading={reading() && !answered(location)} />
                      </div>
                      <Show when={state().kind !== "foreign"}>
                        <button
                          type="button"
                          class="worktrees-remove"
                          classList={{ risky: state().kind === "dirty" }}
                          aria-label={t("Remove worktree {name}", { name: nameOf(location) })}
                          disabled={!!removing() || !!working() || (state().kind === "unknown" && reading())}
                          title={working() ? t("A chat is working in it.") : undefined}
                          onClick={() => void remove(location)}
                        >
                          <Show when={removing() === location.id} fallback={state().kind === "safe" ? t("Remove") : t("Remove…")}>
                            <span class="spinner" aria-hidden="true" />
                          </Show>
                        </button>
                      </Show>
                    </li>
                  );
                }}
              </For>
            </ul>
          </Show>
          <Show when={problem()}>
            <p class="error" role="alert">{problem()}</p>
          </Show>
          <div class="worktrees-actions">
            <button
              type="button"
              onClick={() => {
                props.close();
                void app.run(() => createWorktree(app, primaryLocation(props.project).id));
              }}
            >
              <Icon name="plus" size="sm" />
              {t("New worktree")}
            </button>
            <Show when={spare().length > 1}>
              <button type="button" disabled={!!removing()} onClick={() => void removeSpare()}>
                {t("Remove {count} finished worktrees…", { count: formatNumber(spare().length) })}
              </button>
            </Show>
          </div>
        </>
      )}
    </FormDialog>
  );
}

function Badges(props: { state: WorktreeSafety; reading: boolean }) {
  const words = (): { text: string; tone: "good" | "warn" | "quiet" }[] => {
    const state = props.state;
    switch (state.kind) {
      case "safe":
        return [{ text: t("Clean"), tone: "good" }, { text: t("Merged"), tone: "quiet" }];
      case "unmerged":
        return [
          { text: t("Clean"), tone: "good" },
          {
            text: state.commits === 1 ? t("1 commit not merged") : t("{count} commits not merged", { count: formatNumber(state.commits) }),
            tone: "warn",
          },
        ];
      case "dirty":
        return [
          {
            text: state.files === 1 ? t("1 uncommitted file") : t("{count} uncommitted files", { count: formatNumber(state.files) }),
            tone: "warn",
          },
        ];
      case "missing":
        return [{ text: t("Folder missing"), tone: "warn" }];
      case "foreign":
        return [{ text: t("Made outside Pengby"), tone: "quiet" }];
      case "unknown":
        return props.reading ? [] : [{ text: t("Status not known"), tone: "quiet" }];
    }
  };
  return (
    <Show when={!props.reading || props.state.kind !== "unknown"} fallback={<span class="spinner" aria-label={t("Loading…")} />}>
      <For each={words()}>{(word) => <span class={"worktrees-badge " + word.tone}>{word.text}</span>}</For>
    </Show>
  );
}
