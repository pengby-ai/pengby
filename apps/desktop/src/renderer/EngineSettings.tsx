import type { EngineInfo, EngineQuotaWindow, UpdateEngineRequest } from "@haarness/sdk";
import { createEffect, createMemo, createSignal, For, Match, on, onCleanup, Show, Switch } from "solid-js";
import { EngineForm } from "./EngineForm";
import { EngineMark } from "./EngineMark";
import { signInInTerminal, terminalSignIn } from "./engine-terminal";
import { configuredMode, ENGINE_CHOICE, engineEfforts, installHint, needsSignIn, quotaPercent, wasAsked } from "./engines";
import { cancelled } from "./error-text";
import { reasoningLabel } from "./reasoning";
import { errorLine, language, t } from "./i18n";
import { SettingRow as Row } from "./SettingRow";
import { Select } from "./Select";
import { Shimmer } from "./Shimmer";
import { useApp } from "./state";
import { Button, confirm, Icon } from "./ui";

/** When an allowance starts over: the time of day while it is less than a
 * day off, the day and time within the week, else the date. */
export function resetTime(value: string, now = Date.now()) {
  const at = new Date(value);
  if (Number.isNaN(at.getTime())) return "";
  const away = at.getTime() - now;
  const day = 24 * 3600_000;
  return new Intl.DateTimeFormat(
    language(),
    away < day
      ? { hour: "numeric", minute: "2-digit" }
      : away < 7 * day
        ? { weekday: "short", hour: "numeric", minute: "2-digit" }
        : { month: "short", day: "numeric" },
  ).format(at);
}

/** Settings → Engines: the coding agents this server's computer has. */
export function EngineSettings() {
  const app = useApp();
  const [adding, setAdding] = createSignal(false);
  const [more, setMore] = createSignal(false);
  const installed = () => app.engines().filter((engine) => engine.available);
  const missing = () => app.engines().filter((engine) => !engine.available);
  // Search can open one that is not installed: its list opens with it.
  createEffect(() => {
    const target = app.state.settingsTarget;
    if (missing().some((engine) => "engine:" + engine.id === target)) setMore(true);
  });
  void app.readEngines({ versions: true });
  return (
    <>
      <div class="setting-block engines-intro" data-setting="Add engine">
        <header>
          <div>
            <h3>{t("Installed on this computer")}</h3>
            <p class="muted">
              {t("Run a chat on another coding agent, or hand it part of the work. Each keeps its own sign-in and models.")}
            </p>
          </div>
          <button type="button" data-search-focus onClick={() => setAdding(true)}>
            <Icon name="plus" size="sm" />
            {t("Add engine")}
          </button>
        </header>
      </div>
      <Show when={adding()}>
        <EngineForm close={() => setAdding(false)} />
      </Show>
      <div class="engine-list">
        <For
          each={installed().map((engine) => engine.id)}
          fallback={<p class="muted engine-none">{t("None found yet. Install one from the list below, then come back.")}</p>}
        >
          {(id) => (
            <Show when={app.engines().find((engine) => engine.id === id)}>
              {(engine) => <EngineRow engine={engine()} />}
            </Show>
          )}
        </For>
      </div>
      <Show when={missing().length}>
        <section class="engines-more">
          <button
            type="button"
            class="disclosure-toggle"
            aria-expanded={more()}
            aria-controls="engines-more"
            onClick={() => setMore((open) => !open)}
          >
            <Icon name="chevron" size="xs" />
            {t("More engines ({count})", { count: missing().length })}
          </button>
          <Show when={more()}>
            <ul id="engines-more" class="engine-missing">
              <For each={missing()}>{(engine) => <MissingEngine engine={engine} />}</For>
            </ul>
          </Show>
        </section>
      </Show>
    </>
  );
}

/** One the computer does not have: how to get it, ready to copy. */
function MissingEngine(props: { engine: EngineInfo }) {
  const app = useApp();
  const hint = () => installHint(props.engine.installHint || props.engine.error || props.engine.description);
  const [copied, setCopied] = createSignal(false);
  let timer: ReturnType<typeof setTimeout> | undefined;
  onCleanup(() => clearTimeout(timer));
  const copy = () =>
    void app.run(async () => {
      await navigator.clipboard.writeText(hint().copy);
      setCopied(true);
      clearTimeout(timer);
      timer = setTimeout(() => setCopied(false), 1800);
    });
  return (
    <li data-setting={"engine:" + props.engine.id}>
      <EngineMark name={props.engine.name} />
      <span class="engine-missing-name">{props.engine.name}</span>
      <Switch
        fallback={
          <span class="engine-hint engine-hint-words" dir="auto" title={hint().copy}>
            <For each={hint().copy.split("`")}>{(part, index) => (index() % 2 ? <code>{part}</code> : part)}</For>
          </span>
        }
      >
        <Match when={hint().url}>
          {(url) => (
            <button type="button" class="engine-hint engine-link" dir="ltr" onClick={() => void app.run(() => window.haarness.openExternal(url()))}>
              {url().replace(/^https?:\/\//, "")}
            </button>
          )}
        </Match>
        <Match when={hint().command}>
          {(command) => (
            <code class="engine-hint" dir="ltr" title={command()}>
              {command()}
            </code>
          )}
        </Match>
      </Switch>
      {/* Words to read are no use on the clipboard. */}
      <Show when={hint().command || hint().url}>
        <Button
          icon={copied() ? "check" : "copy"}
          size="sm"
          label={copied() ? t("Copied") : t("Copy how to install {name}", { name: props.engine.name })}
          onClick={copy}
        />
      </Show>
      <Show when={props.engine.removable}>
        <Button
          icon="trash"
          size="sm"
          label={t("Remove {name}", { name: props.engine.name })}
          onClick={() => void app.run(() => removeEngine(app, props.engine))}
        />
      </Show>
    </li>
  );
}

async function removeEngine(app: ReturnType<typeof useApp>, engine: EngineInfo) {
  const agreed = await confirm(
    t("Remove {name}?", { name: engine.name }),
    t("Chats on it keep their history and cannot go on until you hand them to another engine. The program and its sign-in stay on the computer."),
    { submit: t("Remove"), danger: true },
  );
  if (agreed) await app.removeEngine(engine.id);
}

function EngineRow(props: { engine: EngineInfo }) {
  const app = useApp();
  const engine = () => props.engine;
  const [open, setOpen] = createSignal(false);
  const [checking, setChecking] = createSignal(false);
  const [problem, setProblem] = createSignal("");
  const drawer = () => "engine-" + engine().id.replace(/[^\w-]/g, "_");
  let disposed = false;
  onCleanup(() => (disposed = true));
  createEffect(() => {
    if (app.state.settingsTarget === "engine:" + engine().id) setOpen(true);
  });
  /** Asks the engine about itself. Unasked for (`quiet`), a failure only
   * shows on the row. */
  async function check(refresh: boolean) {
    if (checking()) return;
    setChecking(true);
    setProblem("");
    try {
      await app.probeEngine(engine().id, refresh);
    } catch (error) {
      if (!disposed && !cancelled(error)) setProblem(errorLine(error));
    } finally {
      if (!disposed) setChecking(false);
    }
  }
  async function change(value: UpdateEngineRequest) {
    setProblem("");
    try {
      const saved = await app.updateEngine(engine().id, value);
      // Settings that start another program or account ask it again; the
      // others only made the server forget what it said.
      if (saved.enabled && saved.available) void check(false);
    } catch (error) {
      if (!disposed && !cancelled(error)) setProblem(errorLine(error));
      await app.readEngines({ versions: true });
    }
  }
  // Its models and account are read the first time they are looked at.
  createEffect(
    on([open, () => engine().enabled], ([shown, enabled]) => {
      if (shown && enabled && !wasAsked(engine())) void check(false);
    }),
  );
  const status = createMemo(() => {
    if (!engine().enabled) return;
    switch (engine().authStatus) {
      case "authenticated":
        return { tone: "ready", text: t("Signed in") };
      case "signed_out":
        return { tone: "waiting", text: t("Sign in needed") };
      case "error":
        return { tone: "failed", text: t("Does not respond") };
      default:
        return { tone: "ready", text: t("Ready") };
    }
  });
  const error = () => problem() || (engine().enabled ? engine().error : "") || "";
  return (
    <section class="engine-row" classList={{ open: open() }} data-setting={"engine:" + engine().id} data-engine={engine().id}>
      <div class="engine-head">
        <button
          type="button"
          class="engine-toggle"
          aria-expanded={open()}
          aria-controls={drawer()}
          aria-label={t("Settings for {name}", { name: engine().name })}
          onClick={() => setOpen((value) => !value)}
        >
          <EngineMark name={engine().name} size="lg" />
          <span class="engine-words">
            <span class="engine-title">
              <strong>{engine().name}</strong>
              <Show when={engine().version}>
                <span class="engine-version" dir="ltr">{engine().version}</span>
              </Show>
            </span>
            <span class="engine-about">
              <Show when={checking()} fallback={
                <Show when={status()}>
                  {(value) => (
                    <span class="engine-status" data-tone={value().tone}>
                      <span class="engine-dot" aria-hidden="true" />
                      {value().text}
                    </span>
                  )}
                </Show>
              }>
                <span class="engine-status" role="status">
                  <Shimmer>{t("Checking…")}</Shimmer>
                </span>
              </Show>
              <span class="engine-description" dir="auto" title={engine().description}>{engine().description}</span>
            </span>
          </span>
          <Icon name="chevron" size="xs" class="engine-chevron" />
        </button>
        <input
          type="checkbox"
          role="switch"
          data-search-focus
          aria-label={t("Enable {name}", { name: engine().name })}
          title={engine().enabled ? t("Turn off") : t("Turn on")}
          checked={engine().enabled}
          onChange={(event) => {
            const input = event.currentTarget;
            void change({ enabled: input.checked }).finally(() => (input.checked = engine().enabled));
          }}
        />
      </div>
      <Show when={error()}>
        <p class="engine-problem" role="alert" dir="auto">{error()}</p>
      </Show>
      <Show when={open()}>
        <div id={drawer()} class="engine-drawer">
          <EngineOptions engine={engine()} change={change} />
          <Show when={engine().quotas?.length}>
            <EngineAllowances quotas={engine().quotas ?? []} />
          </Show>
          <div class="toolbar engine-actions">
            <button type="button" disabled={checking() || !engine().enabled} onClick={() => void check(true)}>
              {t("Refresh models & status")}
            </button>
            <Show when={terminalSignIn(engine())}>
              {(method) => (
                <button
                  type="button"
                  classList={{ primary: engine().enabled && needsSignIn(engine()) }}
                  title={method().command ?? undefined}
                  onClick={() => void app.run(() => signInInTerminal(app, engine()))}
                >
                  {t("Sign in from the terminal")}
                </button>
              )}
            </Show>
            <Show when={engine().removable}>
              <button type="button" class="danger engine-remove" onClick={() => void app.run(() => removeEngine(app, engine()))}>
                {t("Remove")}
              </button>
            </Show>
          </div>
        </div>
      </Show>
    </section>
  );
}

function EngineOptions(props: { engine: EngineInfo; change: (value: UpdateEngineRequest) => Promise<void> }) {
  const app = useApp();
  const engine = () => props.engine;
  const known = () => app.state.engineDefaults[engine().id];
  const mode = () => configuredMode(engine(), known()?.mode);
  const model = () => engine().model ?? "";
  /** `listed` after the row that leaves it to the engine, with what is set
   * kept in view when the engine does not list it. */
  const choices = (listed: { value: string; label: string }[], kept: string) => [
    { value: "", label: t("Engine default") },
    ...(kept && !listed.some((item) => item.value === kept) ? [{ value: kept, label: kept }] : []),
    ...listed,
  ];
  const models = () =>
    choices(
      (engine().models ?? [])
        .filter((item) => item.id !== ENGINE_CHOICE)
        .map((item) => ({ value: item.id, label: item.name || item.id })),
      model(),
    );
  const effort = () => engine().effort ?? "";
  const efforts = () =>
    choices(
      engineEfforts(engine(), model()).map((level) => ({ value: level, label: t(reasoningLabel(level)) })),
      effort(),
    );
  const modes = () => {
    const listed = (engine().modes ?? []).map((item) => ({ value: item.id, label: item.name || item.id }));
    const kept = mode();
    return [
      { value: "", label: t("Follow each chat's approvals") },
      ...(kept && !listed.some((item) => item.value === kept) ? [{ value: kept, label: kept }] : []),
      ...listed,
    ];
  };
  const Toggle = (item: { label: string; on: boolean; disabled?: boolean; set: (value: boolean) => UpdateEngineRequest }) => (
    <input
      type="checkbox"
      role="switch"
      aria-label={item.label}
      checked={item.on}
      disabled={item.disabled}
      onChange={(event) => {
        const input = event.currentTarget;
        void props.change(item.set(input.checked)).finally(() => (input.checked = item.on));
      }}
    />
  );
  const target = (name: string) => `engine:${engine().id}:${name}`;
  return (
    <>
      <Row title="Use directly in chats" description="Offers its models in the model picker." target={target("direct")}>
        <Toggle label={t("Use directly in chats")} on={engine().directEnabled} set={(direct) => ({ direct })} />
      </Row>
      <Row title="Take work by name" description="Pengby can give it part of the work when you ask for it by name." target={target("delegate")}>
        <Toggle label={t("Take work by name")} on={!!engine().delegateEnabled} set={(delegate) => ({ delegate })} />
      </Row>
      <Row
        title="Allow Pengby to delegate automatically"
        description="Off by default: Pengby only hands off work when your message names this engine."
        target={target("autoDelegate")}
      >
        <Toggle
          label={t("Allow Pengby to delegate automatically")}
          on={engine().autoDelegate && !!engine().delegateEnabled}
          disabled={!engine().delegateEnabled}
          set={(autoDelegate) => ({ autoDelegate })}
        />
      </Row>
      <Show when={engine().capabilities?.hostMcpBridge}>
        <Row
          title="Share Pengby's tools"
          description="Lets this engine use Pengby's browser, computer use, previews, skills, MCP servers, memory, chat history and other engines."
          target={target("hostMcp")}
        >
          <Toggle label={t("Share Pengby's tools")} on={!!engine().hostMcp} set={(hostMcp) => ({ hostMcp })} />
        </Row>
      </Show>
      <Row title="Default model" target={target("model")}>
        <Select
          aria-label={t("Default model")}
          value={model()}
          options={models()}
          onChange={(value) => value !== model() && void props.change({ model: value })}
        />
      </Row>
      {/* Nothing to choose where its models have no levels. */}
      <Show when={efforts().length > 1}>
        <Row title="Default effort" target={target("effort")}>
          <Select
            aria-label={t("Default effort")}
            value={effort()}
            options={efforts()}
            onChange={(value) => value !== effort() && void props.change({ effort: value })}
          />
        </Row>
      </Show>
      <Show when={engine().modes?.length}>
        <Row title="Default mode" description="A mode set here is used in every chat on this engine, whatever the chat's approvals." target={target("mode")}>
          <Select
            aria-label={t("Default mode")}
            value={mode()}
            options={modes()}
            onChange={(value) => value !== mode() && void props.change({ mode: value })}
          />
        </Row>
      </Show>
      <Row title="Account folder" description="Where this account keeps its sign-in. Empty for the engine's own." target={target("configDir")}>
        <TextSetting
          label={t("Account folder")}
          value={engine().configDir ?? ""}
          placeholder={t("The engine's own folder")}
          save={(configDir) => props.change({ configDir })}
        />
      </Row>
      <Row title="Program override" description="Another copy of the program to start. The one in use shows until you type a path." target={target("command")}>
        <TextSetting
          label={t("Program override")}
          value=""
          placeholder={engine().binary ?? ""}
          save={(command) => props.change({ command })}
          reset={engine().removable ? undefined : { label: t("Use the program Pengby found"), run: () => props.change({ command: "" }) }}
        />
      </Row>
      <Show when={engine().sandboxDescription}>
        <p class="engine-sandbox" dir="auto">{engine().sandboxDescription}</p>
      </Show>
    </>
  );
}

/** A text setting saved when it is left or Enter is pressed; Escape puts
 * back what was saved. */
function TextSetting(props: {
  label: string;
  value: string;
  placeholder: string;
  save: (value: string) => Promise<void>;
  reset?: { label: string; run: () => Promise<void> };
}) {
  let input!: HTMLInputElement;
  const commit = () => {
    const value = input.value.trim();
    if (value === props.value) return;
    void props.save(value).finally(() => {
      if (input.isConnected && document.activeElement !== input) input.value = props.value;
    });
  };
  return (
    <span class="engine-text">
      <input
        ref={input}
        type="text"
        dir="ltr"
        spellcheck={false}
        autocomplete="off"
        aria-label={props.label}
        title={props.value || props.placeholder}
        placeholder={props.placeholder}
        value={props.value}
        onChange={commit}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            input.blur();
          } else if (event.key === "Escape" && input.value !== props.value) {
            event.preventDefault();
            event.stopPropagation();
            input.value = props.value;
          }
        }}
      />
      <Show when={props.reset}>
        {(reset) => (
          <Button icon="undo" size="sm" label={reset().label} onClick={() => void reset().run()} />
        )}
      </Show>
    </span>
  );
}

/** What an account's plan still allows. No amounts of money: a plan is paid
 * for outside Pengby, and what API keys cost is counted elsewhere. */
function EngineAllowances(props: { quotas: EngineQuotaWindow[] }) {
  return (
    <div class="engine-allowances">
      <h4>{t("Usage allowances")}</h4>
      <p class="muted">{t("From your plan with this engine, apart from what API keys cost.")}</p>
      <ul>
        <For each={props.quotas}>
          {(quota) => (
            <li>
              <span class="engine-allowance-name" dir="auto">{quota.label}</span>
              <span
                class="engine-meter"
                role="meter"
                aria-label={quota.label}
                aria-valuemin="0"
                aria-valuemax="100"
                aria-valuenow={quotaPercent(quota)}
                data-tone={quotaPercent(quota) >= 90 ? "low" : undefined}
              >
                <span style={{ width: quotaPercent(quota) + "%" }} />
              </span>
              <span class="engine-allowance-used">{t("{percent}% used", { percent: quotaPercent(quota) })}</span>
              <span class="engine-allowance-reset">
                {quota.resetsAt ? t("Resets {date}", { date: resetTime(quota.resetsAt) }) : ""}
              </span>
            </li>
          )}
        </For>
      </ul>
    </div>
  );
}
