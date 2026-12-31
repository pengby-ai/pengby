import type * as T from "@haarness/sdk";
import { createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { cancelled } from "./error-text";
import { errorLine, language, t } from "./i18n";
import {
  capabilityLabels,
  copyKey,
  createLocalModels,
  diskSize,
  engineNames,
  filesLabel,
  fits,
  memorySize,
  percent,
  RUNNER_PROVIDER,
  searchHub,
  timeLeft,
  type LocalModelsControl,
} from "./local-models";
import "./local-models.css";
import { ProviderIcon } from "./ProviderIcon";
import { Select } from "./Select";
import { SettingRow as Row } from "./SettingRow";
import { Shimmer } from "./Shimmer";
import { useApp } from "./state";
import { Button, confirm, Icon } from "./ui";

/** Settings → Local models: Pengby Model Runner on the server's computer,
 * its models and those of the hub. */
export function LocalModelsSettings() {
  const app = useApp();
  const [problem, setProblem] = createSignal("");
  const failed = (error: unknown) => {
    if (!cancelled(error)) setProblem(errorLine(error));
  };
  const models = createLocalModels({
    api: app.api,
    changed: () => void app.catalogs(true).catch(() => {}),
    ready: (model) => app.notify(t("{model} is ready", { model })),
    failed,
  });
  onMount(() => onCleanup(models.watch()));
  const act = (work: () => Promise<unknown>) => {
    setProblem("");
    void work().catch(failed);
  };
  return <LocalModelsView models={models} act={act} problem={problem()} remote={!!app.state.connection?.remote} use={app.useLocalModel} />;
}

/** The page as `models` has it. */
export function LocalModelsView(props: {
  models: LocalModelsControl;
  /** Runs something a person asked for and shows how it failed. */
  act: (work: () => Promise<unknown>) => void;
  problem: string;
  /** The server is on another computer, and so is the runner's page. */
  remote: boolean;
  use: (model: string) => Promise<void>;
}) {
  const state = () => props.models.state;
  const running = () => !!state().status?.running;
  return (
    <div class="local-models">
      <RunnerCard {...props} />
      <Show when={props.problem}>
        <p class="local-problem" role="alert" dir="auto">{props.problem}</p>
      </Show>
      <Show when={running()}>
        <Show when={state().cluster?.enabled && state().cluster}>
          {(cluster) => <ClusterStrip cluster={cluster()} />}
        </Show>
        <Installed {...props} />
        <Hub {...props} />
      </Show>
    </div>
  );
}

type ViewProps = Parameters<typeof LocalModelsView>[0];

function RunnerCard(props: ViewProps) {
  const status = () => props.models.state.status;
  const busy = () => !!props.models.state.busy.runner;
  // It finishes its replies first, which can take a while.
  const [stopping, setStopping] = createSignal(false);
  const stop = () => {
    setStopping(true);
    return props.models.stop().finally(() => setStopping(false));
  };
  const word = () => {
    const now = status();
    if (!now) return { tone: "off", text: t("Checking…") };
    if (now.running) return { tone: "ready", text: t("Running") };
    return { tone: "off", text: now.installed ? t("Stopped") : t("Not installed") };
  };
  const computer = () => {
    const hardware = status()?.hardware;
    if (!hardware) return "";
    return [
      hardware.chip,
      ...(hardware.gpus ?? []).filter((gpu) => gpu !== hardware.chip),
      hardware.memoryBytes ? t("{size} memory", { size: memorySize(hardware.memoryBytes, language()) }) : "",
    ]
      .filter(Boolean)
      .join(" · ");
  };
  const engines = () =>
    (Object.keys(engineNames) as T.RunnerEngine[]).map((engine) => {
      const known = status()?.engines?.find((item) => item.engine === engine);
      return {
        value: engine,
        label: engine === "auto" ? t("Auto") : engineNames[engine],
        hint: engine === "auto" ? t("Picks the best engine for each model") : known?.detail,
        disabled: known?.available === false,
      };
    });
  return (
    <section class="setting-block local-runner" data-setting="Pengby Model Runner">
      <header>
        <ProviderIcon provider={RUNNER_PROVIDER} size="xl" />
        <div class="local-words">
          <h3>
            Pengby Model Runner
            <Show when={status()?.version}>
              {(version) => <span class="local-version" dir="ltr">{version()}</span>}
            </Show>
          </h3>
          <p class="muted">
            <span class="local-state" data-tone={word().tone} role="status">
              <span class="local-dot" aria-hidden="true" />
              {word().text}
            </span>
            <Show when={computer()}>
              <span dir="auto">{computer()}</span>
            </Show>
          </p>
        </div>
        <Show when={status()?.running && status()}>
          {(status) => (
            <button
              type="button"
              disabled={props.remote && status().local}
              title={props.remote && status().local ? t("Open {url} on the server's computer", { url: status().dashboardUrl }) : undefined}
              onClick={() => {
                const url = status().dashboardUrl;
                props.act(() => window.haarness.openExternal(url));
              }}
            >
              <Icon name="external" size="sm" />
              {t("Open dashboard")}
            </button>
          )}
        </Show>
        <Show when={status()?.local && status()?.installed}>
          <button
            type="button"
            data-search-focus
            classList={{ primary: !status()?.running }}
            disabled={busy()}
            onClick={() => props.act(status()?.running ? stop : props.models.start)}
          >
            {stopping() ? <Shimmer>{t("Stopping…")}</Shimmer> : status()?.running ? t("Stop") : busy() ? <Shimmer>{t("Starting…")}</Shimmer> : t("Start")}
          </button>
        </Show>
      </header>
      <Show when={!status()?.running && status()}>
        {(stopped) => (
          <Show
            when={stopped().installCommand}
            fallback={<p class="muted local-note" dir="auto">{stopped().installed ? t("Open models that run on your own computers, with no account or API key.") : stopped().message}</p>}
          >
            {(command) => <Install command={command()} check={() => props.act(props.models.refresh)} />}
          </Show>
        )}
      </Show>
      <Show when={status()?.running}>
        <Show when={status()?.message}>
          <p class="local-problem" role="alert" dir="auto">{status()?.message}</p>
        </Show>
        <Row title="Engine" description="The software that runs the models.">
          <Select
            aria-label={t("Engine")}
            value={status()?.engine ?? "auto"}
            disabled={busy()}
            options={engines()}
            onChange={(value) => value !== status()?.engine && props.act(() => props.models.setEngine(value as T.RunnerEngine))}
          />
        </Row>
      </Show>
    </section>
  );
}

function Install(props: { command: string; check: () => void }) {
  const app = useApp();
  const [copied, setCopied] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  const copy = () =>
    void app.run(async () => {
      await navigator.clipboard.writeText(props.command);
      setCopied(true);
      clearTimeout(timer);
      timer = setTimeout(() => setCopied(false), 1800);
    });
  return (
    <div class="local-install">
      <p class="muted">{t("Open models that run on your own computers, with no account or API key.")}</p>
      <p>{t("Run this in a terminal to install it:")}</p>
      <div class="local-command">
        <code dir="ltr">{props.command}</code>
        <Button icon={copied() ? "check" : "copy"} size="sm" label={copied() ? t("Copied") : t("Copy command")} onClick={copy} />
      </div>
      <button type="button" onClick={props.check}>{t("Check again")}</button>
    </div>
  );
}

function ClusterStrip(props: { cluster: T.RunnerClusterSummary }) {
  const peers = () => props.cluster.peers ?? [];
  return (
    <section class="local-cluster" aria-label={t("Cluster")}>
      <strong>{t("Cluster")}</strong>
      <span class="muted">
        {peers().length === 1 ? t("1 paired computer") : t("{count} paired computers", { count: peers().length })}
      </span>
      <ul>
        <For each={peers()}>
          {(peer) => (
            <li title={(peer.loadedModels ?? []).join(", ") || undefined}>
              <span class="local-dot" data-tone={peer.health === "online" ? "ready" : peer.health === "degraded" ? "waiting" : "off"} aria-hidden="true" />
              <span dir="auto">{peer.name}</span>
              <span class="muted">
                {peer.health === "offline"
                  ? t("Offline")
                  : t("{size} memory", { size: memorySize(peer.totalMemoryBytes ?? 0, language()) })}
              </span>
            </li>
          )}
        </For>
      </ul>
    </section>
  );
}

function Installed(props: ViewProps) {
  const list = () => props.models.state.installed;
  /** The model the chat is being given, which waits until the server has it. */
  const [using, setUsing] = createSignal("");
  const use = (id: string) => {
    setUsing(id);
    return props.use(id).finally(() => setUsing(""));
  };
  /** Its name, which the hub may know where the runner kept only the id. */
  const nameOf = (model: T.RunnerInstalledModel) =>
    model.name && model.name !== model.id
      ? model.name
      : (props.models.state.hub?.find((entry) => entry.id === model.id)?.name ?? model.id);
  /** `name`, with the files it is about where the model is here in two formats. */
  const exactly = (name: string, model: T.RunnerInstalledModel) =>
    list().filter((other) => other.id === model.id).length > 1 ? `${name} (${filesLabel(model)})` : name;
  async function remove(model: T.RunnerInstalledModel) {
    // As it is now: the list may change while the question is open.
    const files = { ...model };
    const agreed = await confirm(
      t("Delete {model}?", { model: exactly(nameOf(files), files) }),
      t("You can download it again later"),
      { submit: t("Delete"), danger: true },
    );
    if (agreed) await props.models.remove(files);
  }
  return (
    <section class="local-section">
      <h3>{t("Models on this computer")}</h3>
      <ul class="local-list">
        <For
          each={list().map(copyKey)}
          fallback={<li class="muted local-none">{t("No models yet. Download one from the hub below.")}</li>}
        >
          {(key) => (
            <Show when={list().find((model) => copyKey(model) === key)}>
              {(model) => {
                const id = model().id;
                const busy = () => !!props.models.state.busy[id];
                return (
                  <li class="local-row" data-model={id}>
                    <Named id={id} name={nameOf(model())}>
                      <Show when={model().loaded}>
                        <span class="badge active local-badge">{t("In memory")}</span>
                      </Show>
                      <Show when={filesLabel(model())}>
                        <span class="badge local-badge" dir="ltr">{filesLabel(model())}</span>
                      </Show>
                      <Show when={model().engine}>
                        {(engine) => <span class="badge local-badge">{engineNames[engine()]}</span>}
                      </Show>
                      <span class="local-size">{diskSize(model().sizeBytes ?? 0, language())}</span>
                    </Named>
                    <div class="local-actions">
                      <Show when={model().loaded}>
                        <button type="button" title={t("Frees its memory and keeps its files")} disabled={busy()} onClick={() => props.act(() => props.models.unload(id))}>
                          {t("Unload")}
                        </button>
                      </Show>
                      <Show when={!model().capabilities?.embeddings}>
                        <button type="button" disabled={busy() || !!using()} onClick={() => props.act(() => use(id))}>
                          {using() === id ? <Shimmer>{t("Working…")}</Shimmer> : t("Use model")}
                        </button>
                      </Show>
                      <Button icon="trash" size="sm" label={t("Delete {model}", { model: exactly(id, model()) })} disabled={busy()} onClick={() => props.act(() => remove(model()))} />
                    </div>
                  </li>
                );
              }}
            </Show>
          )}
        </For>
      </ul>
    </section>
  );
}

/** A model's name, its id where that says more, and its badges. */
function Named(props: { id: string; name?: string; children: import("solid-js").JSX.Element }) {
  return (
    <div class="local-words">
      <span class="local-name">
        <strong dir="auto">{props.name || props.id}</strong>
        <Show when={props.name && props.name !== props.id}>
          <code dir="ltr">{props.id}</code>
        </Show>
      </span>
      <span class="local-badges">{props.children}</span>
    </div>
  );
}

function Hub(props: ViewProps) {
  const [query, setQuery] = createSignal("");
  const here = createMemo(() => new Set(props.models.state.installed.map((model) => model.id)));
  /** What the hub offers, after the downloads it does not list. */
  const offered = createMemo((): T.RunnerCatalogEntry[] => {
    const hub = props.models.state.hub ?? [];
    const others = props.models
      .underWay()
      .filter((download) => !hub.some((model) => model.id === download.model))
      .map((download) => ({ id: download.model, name: download.model }));
    return [...others, ...hub].filter((model) => !here().has(model.id));
  });
  const shown = createMemo(() => searchHub(offered(), query(), (label) => (label ? t(label) : "")));
  return (
    <section class="local-section" data-setting="Pengby Model Hub">
      <header>
        <h3>Pengby Model Hub</h3>
        <input
          type="search"
          data-search-focus
          placeholder={t("Search models…")}
          aria-label={t("Search models")}
          value={query()}
          onInput={(event) => setQuery(event.currentTarget.value)}
        />
      </header>
      <Show when={props.models.state.hub} fallback={<p class="muted"><Shimmer>{t("Loading models…")}</Shimmer></p>}>
        <ul class="local-list">
          <For each={shown().map((model) => model.id)} fallback={<li class="muted local-none">{t("No model matches that search.")}</li>}>
            {(id) => (
              <Show when={offered().find((model) => model.id === id)}>
                {(model) => <HubRow {...props} model={model()} />}
              </Show>
            )}
          </For>
        </ul>
      </Show>
    </section>
  );
}

function HubRow(props: ViewProps & { model: T.RunnerCatalogEntry }) {
  const download = () => props.models.downloadOf(props.model.id);
  const fit = () => fits[props.model.fit ?? "unknown"];
  return (
    <li class="local-row" data-model={props.model.id}>
      <Named id={props.model.id} name={props.model.name}>
        <Show when={fit()}>
          {(value) => (
            <span class="badge local-badge local-fit" data-tone={value().tone} title={props.model.fitDetail ?? undefined}>
              {t(value().label)}
            </span>
          )}
        </Show>
        <For each={capabilityLabels(props.model.capabilities)}>
          {(label) => <span class="badge local-badge">{t(label)}</span>}
        </For>
        <Show when={filesLabel(props.model)}>
          <span class="badge local-badge" dir="ltr">{filesLabel(props.model)}</span>
        </Show>
        <Show when={props.model.sizeBytes}>
          {(bytes) => <span class="local-size">{diskSize(bytes(), language())}</span>}
        </Show>
      </Named>
      <Show
        when={download()}
        fallback={
          <button
            type="button"
            class="local-download"
            aria-label={t("Download {model}", { model: props.model.id })}
            title={fit()?.tone === "poor" ? (props.model.fitDetail ?? undefined) : undefined}
            disabled={!!props.models.state.busy[props.model.id]}
            onClick={() => props.act(() => props.models.pull(props.model.id))}
          >
            <Icon name="download" size="sm" />
            {fit()?.tone === "poor" ? t("Download anyway") : t("Download")}
          </button>
        }
      >
        {(value) => <Progress download={value()} cancel={() => props.act(() => props.models.cancel(value()))} />}
      </Show>
    </li>
  );
}

function Progress(props: { download: T.RunnerDownload; cancel: () => void }) {
  const share = () => percent(props.download);
  const words = () => {
    const { state, downloadedBytes = 0, totalBytes = 0, bytesPerSecond = 0 } = props.download;
    return [
      state === "queued" ? t("Waiting") : state === "verifying" ? t("Checking") : "",
      totalBytes ? t("{size} of {total}", { size: diskSize(downloadedBytes, language()), total: diskSize(totalBytes, language()) }) : "",
      state === "downloading" && bytesPerSecond >= 1 ? diskSize(bytesPerSecond, language()) + "/s" : "",
      timeLeft(props.download) ? t("{time} left", { time: timeLeft(props.download) }) : "",
    ]
      .filter(Boolean)
      .join(" · ");
  };
  return (
    <div class="local-progress">
      <div
        class="local-bar"
        role="progressbar"
        aria-label={t("Downloading {model}", { model: props.download.model })}
        aria-valuemin="0"
        aria-valuemax="100"
        aria-valuenow={share()}
        aria-valuetext={words()}
      >
        <span style={{ width: (share() ?? 0) + "%" }} />
      </div>
      <span class="local-progress-words">{words()}</span>
      <Button icon="close" size="sm" label={t("Cancel download")} onClick={props.cancel} />
    </div>
  );
}
