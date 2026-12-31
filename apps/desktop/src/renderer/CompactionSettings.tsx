import { Match, Show, Switch, createEffect, createMemo, createSignal, on } from "solid-js";
import { changeLayer, inTurn, projectFiles, readLayer, type ConfigLayer } from "./config-layer";
import { compactionMode, compactionTrigger, readCompaction, setCompaction, type CompactionMode } from "./config-rules";
import { cancelled } from "./error-text";
import { errorLine, language, t } from "./i18n";
import { Select } from "./Select";
import { useApp } from "./state";
import "./permission-settings.css";

/** When a long chat's older messages are summarized to make room, and what that comes to for the model in use. */
export function CompactionSettings() {
  const app = useApp();
  const mayProject = () => app.state.connection?.info.projectTrusted !== false && !app.state.connection?.chatHome;
  const [layers, setLayers] = createSignal<{ global: ConfigLayer; project?: ConfigLayer }>();
  const [error, setError] = createSignal("");
  const turn = inTurn();
  /** The choice made, before it holds a number of its own. */
  const [picked, setPicked] = createSignal<CompactionMode>();
  createEffect(
    on(
      () => [app.state.connection?.id, app.state.catalogVersion] as const,
      async ([connection]) => {
        try {
          const [global, project] = await Promise.all([
            readLayer(app.native, "global", "compaction"),
            connection && mayProject() ? readLayer(app.native, "project", "compaction", projectFiles(connection)) : undefined,
          ]);
          if (connection === app.state.connection?.id) setLayers({ global, project });
        } catch (cause) {
          if (!cancelled(cause)) setError(errorLine(cause));
        }
      },
    ),
  );
  const own = createMemo(() => readCompaction(layers()?.global.config ?? {}));
  /** What counts here, the project's own file included. */
  const effective = createMemo(() => readCompaction(layers()?.global.config ?? {}, layers()?.project?.config ?? {}, layers()?.project?.above ?? {}));
  const overridden = () => [layers()?.project?.config, layers()?.project?.above].some((config) => !!config && "compaction" in config);
  const mode = () => picked() ?? compactionMode(own());
  const model = createMemo(() => {
    const chat = app.state.threads.find((item) => item.id === app.state.selected);
    const info = app.state.connection?.info;
    const provider = app.state.providers.find((item) => item.id === (chat?.provider ?? info?.defaultProvider));
    const found = provider?.models.find((item) => item.id === (chat?.model ?? info?.defaultModel));
    return found?.contextWindow
      ? { name: found.displayName, window: found.contextWindow, output: found.maxOutputTokens ?? undefined }
      : { name: "", window: 200_000, output: undefined };
  });
  const tokens = (value: number) =>
    new Intl.NumberFormat(language(), { notation: "compact", maximumFractionDigits: 1 }).format(value);
  const preview = () => {
    const { name, window } = model();
    const values = { at: tokens(compactionTrigger(effective(), model())), window: tokens(window), name };
    return name
      ? t("With {name}: at {at} of its {window} tokens", values)
      : t("With a {window}-token model: at {at} tokens", values);
  };
  async function save(next: CompactionMode, value: { percent?: number; tokens?: number } = {}) {
    setPicked(next);
    try {
      const global = await turn(() => changeLayer(app.native, "global", "compaction", (text) => setCompaction(text, next, value)));
      setLayers((now) => now && { ...now, global: { ...now.global, ...global } });
      setError("");
    } catch (cause) {
      if (!cancelled(cause)) setError(errorLine(cause));
    } finally {
      // Unless another choice was made while this one was saved.
      if (picked() === next) setPicked(undefined);
    }
  }
  const number = (event: Event & { currentTarget: HTMLInputElement }) =>
    event.currentTarget.checkValidity() ? event.currentTarget.valueAsNumber : NaN;
  return (
    <div class="setting-row" data-setting="Automatic compaction">
      <div>
        <strong>{t("Automatic compaction")}</strong>
        <p>{t("When a chat nears its model's limit, older messages are summarized to make room.")}</p>
        <Show when={effective().enabled && layers()}>
          <p class="compaction-preview" role="status">{preview()}</p>
        </Show>
        <Show when={overridden()}>
          <p>{t("This project's own file sets this too, and counts here.")}</p>
        </Show>
        <Show when={error()}>
          <p role="alert">{error()}</p>
        </Show>
      </div>
      <div class="compaction-controls">
        <Switch>
          <Match when={mode() === "percent"}>
            <label class="compaction-number">
              <input
                type="number"
                min="10"
                max="100"
                step="1"
                aria-label={t("Share of the context window, in percent")}
                value={Math.round(own().threshold * 100)}
                onChange={(event) => {
                  const percent = number(event);
                  if (percent) void save("percent", { percent });
                }}
              />
              %
            </label>
          </Match>
          <Match when={mode() === "tokens"}>
            <label class="compaction-number">
              <input
                type="number"
                min="1000"
                step="1000"
                aria-label={t("Tokens to keep free")}
                value={own().reserve ?? 32_000}
                onChange={(event) => {
                  const kept = number(event);
                  if (kept) void save("tokens", { tokens: kept });
                }}
              />
              {t("tokens free")}
            </label>
          </Match>
        </Switch>
        <Select
          aria-label={t("Automatic compaction")}
          value={mode()}
          disabled={!layers()}
          options={[
            { value: "automatic", label: t("Automatic") },
            { value: "percent", label: t("Custom %") },
            { value: "tokens", label: t("Fixed tokens") },
            { value: "off", label: t("Off") },
          ]}
          onChange={(value) =>
            void save(value as CompactionMode, { percent: Math.round(own().threshold * 100) === 85 ? 70 : undefined, tokens: own().reserve })
          }
        />
      </div>
    </div>
  );
}
