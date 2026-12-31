import type { EngineRegistryResponse, RegistryEngineInfo } from "@haarness/sdk";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { createStore } from "solid-js/store";
import { EngineMark } from "./EngineMark";
import { engineIdFor, splitArguments } from "./engines";
import { cancelled } from "./error-text";
import { FormDialog } from "./FormDialog";
import { errorLine, t } from "./i18n";
import { Select } from "./Select";
import { useApp } from "./state";
import { Icon } from "./ui";

type Way = "account" | "registry" | "command";

/** Adds an engine: another account of one Pengby knows, one from the public
 * registry, or a program of the person's own that speaks ACP. */
export function EngineForm(props: { close: () => void }) {
  const app = useApp();
  const drivers = () => app.engines().filter((engine) => engine.builtin);
  const [way, setWay] = createSignal<Way>("account");
  const [form, setForm] = createStore({
    driver: (drivers().find((engine) => engine.available) ?? drivers()[0])?.id ?? "",
    account: "",
    folder: "",
    name: "",
    command: "",
    args: "",
  });
  const ways: { value: Way; label: string }[] = [
    { value: "account", label: t("Add account") },
    { value: "registry", label: t("ACP Registry") },
    { value: "command", label: t("Local command") },
  ];
  const about = () =>
    ({
      account: t("Another sign-in of an engine you have, kept in a folder of its own."),
      registry: t("Agents published for the Agent Client Protocol. They start turned off."),
      command: t("Any program on the computer that speaks the Agent Client Protocol."),
    })[way()];
  let group!: HTMLDivElement;
  async function save() {
    const taken = app.engines().map((engine) => engine.id);
    const account = way() === "account";
    const name = (account ? form.account : form.name).trim();
    const added = await app.addEngine({
      id: engineIdFor(name, taken),
      config: account
        ? { driver: form.driver, name, configDir: form.folder.trim(), enabled: true }
        : {
            name,
            protocol: "acp",
            command: form.command.trim(),
            args: splitArguments(form.args),
            enabled: true,
          },
    });
    // It says what it offers once asked; that can take a while, and the row
    // shows it.
    void app.probeEngine(added.id).catch(() => {});
    app.notify(t("{name} was added.", { name: added.name }));
  }
  const incomplete = () =>
    way() === "account"
      ? !form.driver || !form.account.trim() || !form.folder.trim()
      : !form.name.trim() || !form.command.trim();
  return (
    <FormDialog
      class="engine-dialog"
      title={t("Add engine")}
      submit={way() === "registry" ? undefined : t("Add engine")}
      pendingLabel={t("Adding…")}
      submitDisabled={incomplete()}
      save={save}
      close={props.close}
    >
      {(busy) => (
        <>
          <div
            ref={group}
            class="segmented engine-ways"
            role="radiogroup"
            aria-label={t("Where the engine comes from")}
            onKeyDown={(event) => {
              const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[event.key];
              if (!step) return;
              event.preventDefault();
              // Left and right follow the reading direction.
              const flip = /^Arrow[LR]/.test(event.key) && getComputedStyle(group).direction === "rtl" ? -1 : 1;
              const at = ways.findIndex((item) => item.value === way());
              const next = ways[(at + step * flip + ways.length) % ways.length];
              setWay(next.value);
              queueMicrotask(() => group.querySelector<HTMLElement>(`[data-value="${next.value}"]`)?.focus());
            }}
          >
            <For each={ways}>
              {(item) => (
                <button
                  type="button"
                  role="radio"
                  data-value={item.value}
                  aria-checked={way() === item.value}
                  tabIndex={way() === item.value ? 0 : -1}
                  onClick={() => setWay(item.value)}
                >
                  {item.label}
                </button>
              )}
            </For>
          </div>
          <p class="muted engine-way-about">{about()}</p>
          <Show when={way() === "account"}>
            <label class="field">
              <span>{t("Engine")}</span>
              <Select
                aria-label={t("Engine")}
                disabled={busy()}
                value={form.driver}
                options={drivers().map((engine) => ({
                  value: engine.id,
                  label: engine.name,
                  hint: engine.available ? undefined : t("not installed"),
                  icon: () => <EngineMark name={engine.name} size="sm" />,
                }))}
                onChange={(value) => setForm("driver", value)}
              />
            </label>
            <div class="form-grid">
              <label class="field">
                <span>{t("Name")}</span>
                <input
                  autofocus
                  value={form.account}
                  placeholder={form.driver + "-work"}
                  onInput={(event) => setForm("account", event.currentTarget.value)}
                />
              </label>
              <label class="field">
                <span>{t("Account folder")}</span>
                <input
                  dir="ltr"
                  spellcheck={false}
                  value={form.folder}
                  placeholder={`~/.${form.driver}-work`}
                  onInput={(event) => setForm("folder", event.currentTarget.value)}
                />
              </label>
            </div>
          </Show>
          <Show when={way() === "registry"}>
            <Registry />
          </Show>
          <Show when={way() === "command"}>
            <label class="field">
              <span>{t("Display name")}</span>
              <input
                value={form.name}
                placeholder={t("Team agent")}
                onInput={(event) => setForm("name", event.currentTarget.value)}
              />
            </label>
            <div class="form-grid">
              <label class="field">
                <span>{t("Command")}</span>
                <input
                  dir="ltr"
                  spellcheck={false}
                  value={form.command}
                  placeholder="my-agent"
                  onInput={(event) => setForm("command", event.currentTarget.value)}
                />
              </label>
              <label class="field">
                <span>{t("Arguments")}</span>
                <input
                  dir="ltr"
                  spellcheck={false}
                  value={form.args}
                  placeholder="acp"
                  onInput={(event) => setForm("args", event.currentTarget.value)}
                />
              </label>
            </div>
          </Show>
        </>
      )}
    </FormDialog>
  );
}

/** How this computer would get an entry: a way that is ready to use, one
 * with a published checksum first. */
const distribution = (entry: RegistryEngineInfo) => {
  const ways = entry.distributions ?? [];
  return (
    ways.find((way) => way.ready && way.checksum) ??
    ways.find((way) => way.ready) ??
    ways[0]
  );
};

function Registry() {
  const app = useApp();
  const [registry, setRegistry] = createSignal<EngineRegistryResponse>();
  const [error, setError] = createSignal("");
  const [query, setQuery] = createSignal("");
  /** The entry being installed, and one waiting for a second word because
   * nothing vouches for its download. */
  const [installing, setInstalling] = createSignal("");
  const [doubted, setDoubted] = createSignal("");
  const [installed, setInstalled] = createSignal<string[]>([]);
  let disposed = false;
  onCleanup(() => (disposed = true));
  const read = (refresh = false) => {
    setError("");
    void app
      .api<EngineRegistryResponse>("engineRegistry", { refresh })
      .then((value) => !disposed && setRegistry(value))
      .catch((cause) => !disposed && !cancelled(cause) && setError(errorLine(cause)));
  };
  createEffect(() => {
    if (app.state.connection?.id) read();
  });
  const entries = createMemo(() => {
    const words = query().toLowerCase().split(/\s+/).filter(Boolean);
    return (registry()?.entries ?? []).filter((entry) => {
      const text = `${entry.name} ${entry.id} ${entry.description}`.toLowerCase();
      return words.every((word) => text.includes(word));
    });
  });
  async function install(entry: RegistryEngineInfo) {
    const way = distribution(entry);
    if (!way || installing()) return;
    // A download nobody published a checksum for needs the person's word.
    const unchecked = way.kind === "binary" && !way.checksum;
    if (unchecked && doubted() !== entry.id) return void setDoubted(entry.id);
    setDoubted("");
    setError("");
    setInstalling(entry.id);
    try {
      await app.api("installEngine", entry.id, {
        distribution: way.kind,
        ...(unchecked ? { allowUnverified: true } : {}),
      });
      if (disposed) return;
      setInstalled((ids) => [...ids, entry.id]);
      await app.readEngines({ versions: true });
    } catch (cause) {
      if (!disposed && !cancelled(cause)) setError(errorLine(cause));
    } finally {
      if (!disposed) setInstalling("");
    }
  }
  return (
    <div class="engine-registry">
      <input
        type="search"
        aria-label={t("Search the registry")}
        placeholder={t("Search…")}
        value={query()}
        onInput={(event) => setQuery(event.currentTarget.value)}
      />
      <Show when={error()}>
        <p class="form-error" role="alert">{error()}</p>
      </Show>
      <Show when={registry()?.stale}>
        <p class="muted engine-stale">{t("The registry could not be reached. This is the last list read from it.")}</p>
      </Show>
      <Show
        when={registry()}
        fallback={
          <Show when={!error()}>
            <p class="muted" role="status">{t("Reading the registry…")}</p>
          </Show>
        }
      >
        <ul>
          <For each={entries()} fallback={<li class="muted engine-registry-none">{t("No matches")}</li>}>
            {(entry) => {
              const way = () => distribution(entry);
              const here = () => !!entry.installedVersion || installed().includes(entry.id);
              return (
                <li data-registry-entry={entry.id}>
                  <EngineMark name={entry.name} size="lg" />
                  <span class="engine-words">
                    <span class="engine-title">
                      <strong>{entry.name}</strong>
                      <span class="engine-version" dir="ltr">{entry.version}</span>
                      <Show when={way()}>
                        {(way) => (
                          <span
                            class="engine-verified"
                            data-verified={way().checksum ? "" : undefined}
                            title={
                              way().checksum
                                ? t("Pengby checks the download against its published checksum.")
                                : t("No published checksum, so Pengby cannot check what is downloaded.")
                            }
                          >
                            <Icon name={way().checksum ? "todo-done" : "info"} size="xs" />
                            {way().checksum ? t("Verified") : t("Unverified")}
                          </span>
                        )}
                      </Show>
                    </span>
                    <span class="engine-description" dir="auto" title={entry.description}>{entry.description}</span>
                  </span>
                  <Show
                    when={!here()}
                    fallback={
                      <span class="engine-installed">
                        <Icon name="check" size="xs" />
                        {t("Installed")}
                      </span>
                    }
                  >
                    <button
                      type="button"
                      aria-label={
                        doubted() === entry.id
                          ? `${t("Install anyway")}: ${entry.name}`
                          : t("Install {name}", { name: entry.name })
                      }
                      disabled={!way()?.ready || !!installing()}
                      title={way()?.ready ? way()?.source : t("Not available for this computer")}
                      onClick={() => void install(entry)}
                    >
                      {installing() === entry.id
                        ? t("Installing…")
                        : doubted() === entry.id
                          ? t("Install anyway")
                          : t("Install")}
                    </button>
                  </Show>
                </li>
              );
            }}
          </For>
        </ul>
      </Show>
    </div>
  );
}
