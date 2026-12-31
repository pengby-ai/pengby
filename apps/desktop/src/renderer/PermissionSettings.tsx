import { For, Show, createEffect, createMemo, createSignal, on } from "solid-js";
import { changeLayer, inTurn, projectFiles, readLayer, type ConfigLayer, type ConfigScope } from "./config-layer";
import { permissionRules, removePattern, setPattern, setToolAction, toolAction, type PatternRule, type RuleAction } from "./config-rules";
import { cancelled } from "./error-text";
import { errorLine, t } from "./i18n";
import { permissionTools } from "./permission-tools";
import { Segmented } from "./Segmented";
import { Select } from "./Select";
import { PathText } from "./SettingRow";
import { useApp } from "./state";
import { Button } from "./ui";
import "./permission-settings.css";

const named = new Set<string>(permissionTools.map((tool) => tool.id));

export function PermissionSettings() {
  const app = useApp();
  const mayProject = () => app.state.connection?.info.projectTrusted !== false && !app.state.connection?.chatHome;
  const [scope, setScope] = createSignal<ConfigScope>("global");
  const [layers, setLayers] = createSignal<Partial<Record<ConfigScope, ConfigLayer>>>({});
  const [error, setError] = createSignal("");
  const turn = inTurn();
  let reading = 0;
  async function read() {
    const mine = ++reading;
    const connection = app.state.connection?.id;
    try {
      const [global, project] = await Promise.all([
        readLayer(app.native, "global", "permission"),
        connection && mayProject() ? readLayer(app.native, "project", "permission", projectFiles(connection)) : undefined,
      ]);
      if (mine !== reading) return;
      setLayers({ global, project });
      setError("");
    } catch (cause) {
      if (mine === reading && !cancelled(cause)) setError(errorLine(cause));
    }
  }
  createEffect(
    on(
      // A file changed elsewhere (an editor, the terminal) is picked up with the catalogs it reloads.
      () => [app.state.connection?.id, app.state.catalogVersion] as const,
      () => void read(),
    ),
  );
  createEffect(() => {
    if (!mayProject()) setScope("global");
  });
  async function change(edit: (text: string) => string) {
    const at = scope();
    try {
      const next = await turn(() => changeLayer(app.native, at, "permission", edit));
      reading++;
      setLayers((now) => ({ ...now, [at]: { ...now[at], ...next } }));
      setError("");
      return true;
    } catch (cause) {
      if (!cancelled(cause)) setError(errorLine(cause));
      return false;
    }
  }
  const layer = () => layers()[scope()];
  const rules = createMemo(() => permissionRules(layer()?.config ?? {}));
  const beneath = createMemo(() => permissionRules((scope() === "project" && layers().global?.config) || {}));
  /** What counts for a tool while this scope says nothing of it. */
  const inherited = (tool: string, fallback: RuleAction) => {
    const from = tool === "*" ? beneath().get("*")?.all : (toolAction(rules(), tool) ?? toolAction(beneath(), tool));
    return from ?? fallback;
  };
  const others = createMemo(() => [...rules().keys()].filter((tool) => !named.has(tool)));
  const [adding, setAdding] = createSignal("");
  return (
    <div class="permission-settings">
      <div class="permission-head">
        <p class="muted">
          {t("What agents may do without asking you. In Auto and Yolo an Ask is answered for you; a Deny always holds.")}
        </p>
        <Show when={mayProject()}>
          <Segmented
            label={t("Rules for")}
            options={[
              { value: "global", label: t("All projects") },
              { value: "project", label: t("This project") },
            ]}
            value={scope()}
            onChange={(value) => {
              setAdding("");
              setScope(value);
            }}
          />
        </Show>
      </div>
      <Show when={error()}>
        <p class="notice-inline" role="alert">{error()}</p>
      </Show>
      <Show when={scope() === "project"}>
        <p class="muted small">{t("A project can be stricter than your own rules. It cannot allow what they deny.")}</p>
      </Show>
      <For each={permissionTools}>
        {(tool) => (
          <ToolRow
            tool={tool.id}
            title={t(tool.title)}
            target={tool.title}
            detail={t(tool.detail)}
            example={tool.example}
            own={rules().get(tool.id)?.all}
            effective={rules().get(tool.id)?.all ?? inherited(tool.id, tool.fallback)}
            patterns={rules().get(tool.id)?.patterns ?? []}
            denied={scope() === "project" && beneath().get(tool.id)?.all === "deny"}
            disabled={!layer()}
            adding={adding() === tool.id}
            onAdd={(open) => setAdding(open ? tool.id : "")}
            change={change}
          />
        )}
      </For>
      <h2 class="section-label">{t("Other tools")}</h2>
      <For each={others()}>
        {(tool) => (
          <ToolRow
            tool={tool}
            title={tool}
            literal
            example="*"
            own={rules().get(tool)?.all}
            effective={rules().get(tool)?.all ?? inherited(tool, "allow")}
            patterns={rules().get(tool)?.patterns ?? []}
            disabled={!layer()}
            adding={adding() === tool}
            onAdd={(open) => setAdding(open ? tool : "")}
            change={change}
          />
        )}
      </For>
      <RuleForm
        label={t("Tool name")}
        example="mcp__docs__*"
        disabled={!layer()}
        add={(tool, action) => change((text) => setToolAction(text, tool, action))}
      />
      <Show when={layer()}>
        {(shown) => (
          <p class="permission-file muted small">
            <span>{t("Saved in")}</span>
            <PathText path={shown().path} local />
          </p>
        )}
      </Show>
      <For each={layer()?.others}>
        {(path) => (
          <p class="permission-file muted small">
            <span>{t("Rules in this file count too, and are changed by hand:")}</span>
            <PathText path={path} local />
          </p>
        )}
      </For>
    </div>
  );
}

const actions = () =>
  [
    { value: "allow", label: t("Allow") },
    { value: "ask", label: t("Ask") },
    { value: "deny", label: t("Deny"), tone: "danger" },
  ] as const;

function ToolRow(props: {
  tool: string;
  title: string;
  target?: string;
  literal?: boolean;
  detail?: string;
  example: string;
  /** What this scope says; undefined where it leaves the tool as it is. */
  own: RuleAction | undefined;
  effective: RuleAction;
  patterns: PatternRule[];
  /** The person's own rules deny it, so this scope has no say. */
  denied?: boolean;
  disabled: boolean;
  adding: boolean;
  onAdd: (open: boolean) => void;
  change: (edit: (text: string) => string) => Promise<boolean>;
}) {
  return (
    <section class="permission-tool" data-setting={props.target}>
      <div class="permission-row">
        <div>
          <strong>
            <Show when={props.literal} fallback={props.title}>
              <code>{props.title}</code>
            </Show>
          </strong>
          <Show when={props.denied || props.detail}>
            <p>{props.denied ? t("Your rules for all projects deny this.") : props.detail}</p>
          </Show>
        </div>
        <span class="permission-tools">
          <Show when={props.own}>
            <Button
              icon="undo"
              size="sm"
              label={t("Use the default for {name}", { name: props.title })}
              disabled={props.disabled}
              onClick={() => void props.change((text) => setToolAction(text, props.tool, undefined))}
            />
          </Show>
          <Show when={props.example}>
            <Button
              icon="plus"
              size="sm"
              label={t("Add an exception to {name}", { name: props.title })}
              active={props.adding}
              disabled={props.disabled}
              onClick={() => props.onAdd(!props.adding)}
            />
          </Show>
        </span>
        <Segmented
          label={props.title}
          options={actions()}
          value={props.denied ? "deny" : props.effective}
          quiet={!props.own}
          disabled={props.disabled || props.denied}
          onChange={(action) => void props.change((text) => setToolAction(text, props.tool, action))}
        />
      </div>
      <Show when={props.patterns.length || props.adding}>
        <ul class="permission-patterns" aria-label={t("Exceptions")}>
          <For each={props.patterns}>
            {(rule) => (
              <li>
                <code title={rule.pattern}>{rule.pattern}</code>
                <Select
                  aria-label={t("Action for {name}", { name: rule.pattern })}
                  value={rule.action}
                  options={[...actions()]}
                  disabled={props.disabled}
                  onChange={(action) =>
                    void props.change((text) => setPattern(text, props.tool, rule.pattern, action as RuleAction))
                  }
                />
                <Button
                  icon="close"
                  size="sm"
                  label={t("Remove {name}", { name: rule.pattern })}
                  disabled={props.disabled}
                  onClick={() => void props.change((text) => removePattern(text, props.tool, rule.pattern))}
                />
              </li>
            )}
          </For>
          <Show when={props.adding}>
            <li class="permission-new">
              <RuleForm
                focus
                label={t("Pattern")}
                example={props.example}
                disabled={props.disabled}
                add={async (pattern, action) => {
                  const done = await props.change((text) => setPattern(text, props.tool, pattern, action));
                  if (done) props.onAdd(false);
                  return done;
                }}
              />
            </li>
          </Show>
        </ul>
      </Show>
    </section>
  );
}

/** A name or pattern and what to do about it. */
function RuleForm(props: {
  label: string;
  example: string;
  disabled: boolean;
  focus?: boolean;
  add: (pattern: string, action: RuleAction) => Promise<boolean>;
}) {
  const [pattern, setPatternText] = createSignal("");
  const [action, setAction] = createSignal<RuleAction>("ask");
  return (
    <form
      class="permission-form"
      onSubmit={(event) => {
        event.preventDefault();
        const words = pattern().trim();
        if (!words || props.disabled) return;
        void props.add(words, action()).then((done) => done && setPatternText(""));
      }}
    >
      <input
        ref={(element) => props.focus && queueMicrotask(() => element.focus())}
        aria-label={props.label}
        placeholder={t("{label}, such as {example}", { label: props.label, example: props.example })}
        value={pattern()}
        dir="ltr"
        spellcheck={false}
        autocomplete="off"
        onInput={(event) => setPatternText(event.currentTarget.value)}
      />
      <Select aria-label={t("Action")} value={action()} options={[...actions()]} onChange={(value) => setAction(value as RuleAction)} />
      <button type="submit" disabled={props.disabled || !pattern().trim()}>
        {t("Add")}
      </button>
    </form>
  );
}
