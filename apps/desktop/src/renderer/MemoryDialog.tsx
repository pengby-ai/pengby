import { t, errorLine } from "./i18n";
import { ManagementPanel } from "./ManagementPanel";
import { For, Show, createEffect, createMemo, createSignal, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { createStore } from "solid-js/store";
import { FormDialog } from "./FormDialog";
import { Select } from "./Select";
import { Segmented } from "./Segmented";
import { memoryProviders, type ExtensionList } from "./memory-providers";
import type { Connection } from "../shared";
import { useApp } from "./state";
import { confirm } from "./ui";
import { cancelled } from "./error-text";
import "./management.css";
interface Memory {
  name: string;
  description: string;
  type: string;
  content?: string;
  revision?: string;
}
interface Status {
  config: { enabled: boolean; indexLimit: number };
  /** The settings file is there but could not be read: memory stays off. */
  settingsUnreadable?: boolean;
  directory: string;
  revision: string;
  memories: Memory[];
}
type Scope = "project" | "user";
export function MemoryDialog(props: { connection: Connection; close: () => void }) {
  const [busy, setBusy] = createSignal(false);
  return (
    <FormDialog
      title={t("Memory")}
      pending={busy()}
      description={t("What agents remember between chats. Kept outside the repository.")}
      close={props.close}
      save={async () => {}}
    >
      {() => <MemoryPanel connection={props.connection} pending={setBusy} />}
    </FormDialog>
  );
}
/** The memory of the project and the person's own, one at a time, and the
 * extensions that add one. In the dialog and in Settings. */
export function MemoryPanel(props: { connection: Connection; pending?: (busy: boolean) => void }) {
  const connection = props.connection;
  const [scope, setScope] = createSignal<Scope>("project");
  const request = <T,>(input: Record<string, unknown>) =>
    window.haarness.native<T>(connection.id, {
      action: "asset",
      kind: "memory",
      input: { ...input, scope: scope() },
    });
  const [state, setState] = createSignal<Status>();
  const [enabled, setEnabled] = createSignal(true),
    [limit, setLimit] = createSignal("200");
  const [error, setError] = createSignal(""),
    [busy, setBusy] = createSignal(false),
    [notice, setNotice] = createSignal("");
  createEffect(() => props.pending?.(busy()));
  const mine = () => scope() === "user";
  const memories = () => state()?.memories ?? [];
  const [editor, setEditor] = createSignal<{ item?: Memory }>();
  function accept(value: Status) {
    setState(value);
    setEnabled(value.config.enabled);
    setLimit(String(value.config.indexLimit));
  }
  async function run(operation: () => Promise<void>) {
    if (busy()) return;
    setBusy(true);
    setError("");
    setNotice("");
    try {
      await operation();
    } catch (error) {
      if (!cancelled(error)) setError(errorLine(error));
    } finally {
      setBusy(false);
    }
  }
  const load = async () =>
    accept(await request<Status>({ action: "status" }));
  onMount(() => {
    if (!connection.remote) void run(load);
  });
  const choose = (next: Scope) => {
    if (busy() || next === scope()) return;
    setScope(next);
    setState(undefined);
    void run(load);
  };
  return (
        <div class="management-panel">
          <Show
            when={!connection.remote}
            fallback={
              <ManagementPanel resource="memory" pending={setBusy} />
            }
          >
            <Segmented
              label={t("Whose memory")}
              value={scope()}
              options={[
                { value: "project", label: t("This project") },
                { value: "user", label: t("Your memory (all projects)") },
              ]}
              onChange={choose}
            />
            <Show when={error()}>
              <p class="form-error" role="alert">
                {error()}
              </p>
            </Show>
            <Show when={notice()}>
              <p class="muted" role="status">
                {notice()}
              </p>
            </Show>
            <Show
              when={state()}
              fallback={
                <p class="muted">
                  {busy()
                    ? t("Loading memory…")
                    : t("Memory could not be loaded.")}
                </p>
              }
            >
              <Show when={state()?.settingsUnreadable}>
                <p class="muted" role="status">
                  {t(
                    "Memory is off because its settings file could not be read. Saving replaces it.",
                  )}
                </p>
              </Show>
              <label class="memory-setting">
                <span>
                  <strong>{mine() ? t("Enable your memory") : t("Enable project memory")}</strong>
                  <small class="muted management-source">
                    {mine()
                      ? t("Agents remember how you like to work, in every project.")
                      : t("Include the memory index in prompts and make memory tools available.")}
                  </small>
                </span>
                <input
                  type="checkbox"
                  role="switch"
                  aria-label={mine() ? t("Enable your memory") : t("Enable project memory")}
                  checked={enabled()}
                  disabled={busy()}
                  onChange={(e) => setEnabled(e.currentTarget.checked)}
                />
              </label>
              <label class="memory-setting">
                <span>
                  <strong>{t("Index limit")}</strong>
                  <small class="muted management-source">
                    {t("Maximum memory summaries included in the prompt.")}
                  </small>
                </span>
                <input
                  aria-label={t("Memory index limit")}
                  type="number"
                  min="1"
                  max="1000"
                  step="1"
                  value={limit()}
                  disabled={busy()}
                  onInput={(e) => setLimit(e.currentTarget.value)}
                />
              </label>
              <div class="management-actions">
                <button
                  type="button"
                  class="primary"
                  disabled={busy()}
                  onClick={() =>
                    void run(async () => {
                      const revision = state()?.revision;
                      if (revision === undefined) return;
                      const indexLimit = Number(limit());
                      if (
                        !Number.isInteger(indexLimit) ||
                        indexLimit < 1 ||
                        indexLimit > 1000
                      )
                        throw Error(
                          t("The index limit is a number from 1 to 1000."),
                        );
                      accept(
                        await request<Status>({
                          action: "configure",
                          revision,
                          config: { enabled: enabled(), indexLimit },
                        }),
                      );
                      setNotice(
                        t(
                          "Memory settings saved. Runtime changes apply when idle.",
                        ),
                      );
                    })
                  }
                >
                  {t("Save memory settings")}
                </button>
              </div>
              <small class="muted management-source">
                {state()?.directory}
              </small>
              <div class="management-card-heading">
                <strong>
                  {memories().length === 1
                    ? t("{count} memory", { count: memories().length })
                    : t("{count} memories", { count: memories().length })}
                </strong>
                <button
                  type="button"
                  disabled={busy()}
                  onClick={() => setEditor({})}
                >
                  {t("Add memory")}
                </button>
              </div>
              <div class="memory-list">
                <For each={memories()}>
                  {(item) => (
                    <article class="management-card">
                      <strong>{item.name}</strong>
                      <span class="muted">
                        {item.type} · {item.description}
                      </span>
                      <div class="management-actions">
                        <button
                          type="button"
                          disabled={busy()}
                          aria-label={t("Edit memory {name}", {
                            name: item.name,
                          })}
                          onClick={() =>
                            void run(async () => {
                              setEditor({
                                item: await request<Memory>({
                                  action: "read",
                                  name: item.name,
                                }),
                              });
                            })
                          }
                        >
                          {t("Edit memory")}
                        </button>
                      </div>
                    </article>
                  )}
                </For>
              </div>
            </Show>
            <button
              type="button"
              disabled={busy()}
              onClick={() => void run(load)}
            >
              {t("Refresh memory")}
            </button>
            <MemoryProviders connection={connection} />
            <Show when={editor()} keyed>
              {(value) => (
                <Portal>
                  <MemoryEditor
                    item={value.item}
                    kind={scope()}
                    close={() => setEditor(undefined)}
                    save={async (input) => {
                      await request(input);
                      await load();
                    }}
                    remove={async () => {
                      if (value.item)
                        await request({
                          action: "delete",
                          name: value.item.name,
                          revision: value.item.revision,
                        });
                      await load();
                    }}
                  />
                </Portal>
              )}
            </Show>
          </Show>
        </div>
  );
}
/** Whose memory agents are told of: Pengby's own, always, and that of each
 * installed extension the person switches on, in every project. */
function MemoryProviders(props: { connection: Connection }) {
  const app = useApp();
  const id = props.connection.id;
  const [list, setList] = createSignal<ExtensionList>();
  const [able, setAble] = createSignal<string[]>([]);
  const [reading, setReading] = createSignal(true);
  const [changing, setChanging] = createSignal("");
  const command = (args: string[]) => window.haarness.command(id, ["extension", ...args], crypto.randomUUID());
  const read = async () => setList(await window.haarness.native<ExtensionList>(id, { action: "extensions", project: false }));
  onMount(() => {
    void (async () => {
      try {
        await read();
        // Which ones have a memory only they can say, once they have loaded.
        if (list()?.entries?.some((item) => item.enabled))
          setAble(((await command(["check"])).value as { memory?: string[] } | null)?.memory ?? []);
      } catch {
        // An extension that does not load is named on the Extensions page.
      } finally {
        setReading(false);
      }
    })();
  });
  const providers = createMemo(() => memoryProviders(list(), able()));
  return (
    <section class="memory-providers" aria-label={t("Memory provider")} data-setting="Memory provider">
      <strong>{t("Memory provider")}</strong>
      <ul>
        <li>
          <span>
            Pengby
            <small>{t("Built in")}</small>
          </span>
          <span class="muted">{t("Always on")}</span>
        </li>
        <For each={reading() ? [] : providers()}>
          {(item) => (
            <li>
              <span>
                <bdi>{item.name}</bdi>
                <small>{item.missing ? t("Its extension is off or has no memory now") : t("Extension")}</small>
              </span>
              <input
                type="checkbox"
                role="switch"
                aria-label={t("Use what {name} remembers", { name: item.name })}
                checked={item.on}
                disabled={!!changing()}
                onChange={(event) => {
                  const field = event.currentTarget;
                  const on = field.checked;
                  setChanging(item.name);
                  void app
                    .run(async () => {
                      try {
                        await command(["memory", item.name, ...(on ? [] : ["--off"])]);
                        await read();
                      } catch (error) {
                        field.checked = !on;
                        throw error;
                      }
                    })
                    .finally(() => setChanging(""));
                }}
              />
            </li>
          )}
        </For>
      </ul>
      <Show when={!reading() && !providers().length}>
        <small class="muted">{t("An installed extension can add a memory of its own, such as a team’s notes.")}</small>
      </Show>
    </section>
  );
}
function MemoryEditor(props: {
  item?: Memory;
  /** What a new one is about, unless the person says otherwise. */
  kind: Scope;
  close: () => void;
  save: (input: Record<string, unknown>) => Promise<void>;
  remove: () => Promise<void>;
}) {
  const [form, setForm] = createStore({
    name: props.item?.name ?? "",
    description: props.item?.description ?? "",
    type: props.item?.type ?? props.kind,
    content: props.item?.content ?? "",
  });
  let dismissed = false;
  const close = () => {
    if (dismissed) return;
    dismissed = true;
    props.close();
  };
  const [deleting, setDeleting] = createSignal(false),
    [error, setError] = createSignal("");
  return (
    <FormDialog
      title={props.item ? t("Edit memory") : t("Add memory")}
      submit={t("Save memory")}
      pending={deleting()}
      close={close}
      save={async () => {
        if (deleting()) throw Error(t("Wait for deletion to finish."));
        if (
          !form.name.trim() ||
          !form.description.trim() ||
          !form.content.trim()
        )
          throw Error(t("Add a name, description, and memory content."));
        await props.save({
          action: props.item ? "save" : "create",
          ...form,
          revision: props.item?.revision,
        });
      }}
    >
      {(busy) => (
        <>
          <label class="field">
            <span>{t("Name")}</span>
            <input
              aria-label={t("Memory name")}
              value={form.name}
              readOnly={!!props.item}
              disabled={deleting()}
              onInput={(e) => setForm("name", e.currentTarget.value)}
            />
          </label>
          <label class="field">
            <span>{t("Description")}</span>
            <input
              aria-label={t("Memory description")}
              value={form.description}
              disabled={deleting()}
              onInput={(e) => setForm("description", e.currentTarget.value)}
            />
          </label>
          <label class="field">
            <span>{t("Type")}</span>
            <Select
              aria-label={t("Memory type")}
              value={form.type}
              disabled={busy() || deleting()}
              options={["user", "feedback", "project", "reference"].map(
                (value) => ({ value, label: value }),
              )}
              onChange={(value) => setForm("type", value)}
            />
          </label>
          <label class="field">
            <span>{t("Content")}</span>
            <textarea
              aria-label={t("Memory content")}
              rows={10}
              value={form.content}
              disabled={deleting()}
              onInput={(e) => setForm("content", e.currentTarget.value)}
            />
          </label>
          <Show when={props.item}>
            <button
              type="button"
              disabled={busy() || deleting()}
              onClick={async () => {
                if (!(await confirm(t("Delete memory?"), form.name, { submit: t("Delete memory"), danger: true }))) return;
                setDeleting(true);
                try {
                  await props.remove();
                  setDeleting(false);
                  close();
                } catch (error) {
                  setDeleting(false);
                  if (!cancelled(error)) setError(errorLine(error));
                }
              }}
            >
              {t("Delete memory")}
            </button>
          </Show>
          <Show when={error()}>
            <p role="alert" class="form-error">
              {error()}
            </p>
          </Show>
        </>
      )}
    </FormDialog>
  );
}
