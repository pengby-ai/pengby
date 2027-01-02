import { t } from "./i18n";
import { ModelPicker } from "./ModelPicker";
import { conversationAgents } from "./agent-selection";
import { providerModelOptions, type ModelOption } from "./provider-model-options";
import { Mark } from "./brand";
import { ENGINE_CHOICE, engineEfforts } from "./engines";
import { ProviderIcon } from "./ProviderIcon";
import { Show } from "solid-js";
import { useApp } from "./state";
import { agentPlace, engineNamed, namesPengby, placeLabel, placeRefusal } from "./agent-engines";
import { EngineMark } from "./EngineMark";
import { Select } from "./Select";
import { modelName } from "../model-names";
import { parseModel } from "./model-selection";

export function ExecutionFields(props: {
  model: string;
  /** The agent edited, for what is said of its engine. */
  name?: string;
  agent?: string;
  variant?: string;
  /** What an agent's file says it runs on, in the file's words. */
  engine?: string;
  disabled: boolean;
  setModel: (value: string) => void;
  setAgent?: (value: string) => void;
  /** Offers the engine beside the model; "" is Pengby. */
  setEngine?: (value: string) => void;
  setVariant?: (value: string) => void;
}) {
  const app = useApp();
  const agents = () => conversationAgents(app.state.agents);
  /** The engine set, as the server lists it; one it does not know keeps the
   * file's word. */
  const engine = () => {
    const word = props.engine;
    return props.setEngine && word && !namesPengby(word) ? { word, info: engineNamed(word, app.engines()) } : undefined;
  };
  /** What it is called, or the file's word for one not known here. */
  const engineName = () => {
    const own = engine();
    return own?.info?.name ?? own?.word ?? "";
  };
  const place = () => agentPlace({ engine: engine()?.info?.id ?? engine()?.word }, app.engines(), app.engineDiscovery.isOn);
  const engineNote = () => (engine() ? placeRefusal(props.name ?? "", place()) : "");
  const models = (): ModelOption[] => {
    const own = engine();
    if (!own) return providerModelOptions(app.state.providers);
    const name = own.info?.name ?? own.word;
    return (own.info?.models ?? [])
      .filter((model) => model.id !== ENGINE_CHOICE)
      .map((model) => ({
        value: model.id,
        label: model.name || model.id,
        triggerIcon: () => <EngineMark name={name} size="sm" />,
        reasoningEfforts: engineEfforts(own.info, model.id),
      }));
  };
  const currentName = () => {
    const key = parseModel(props.model);
    return key
      ? modelName(key.provider, key.model, app.state.providers)
      : props.model;
  };
  return (
    <div class="form-grid">
      <Show when={props.setAgent}>
        <label class="field">
          <span>{t("Agent")}</span>
          <Select
            aria-label={t("Agent")}
            value={props.agent ?? ""}
            disabled={props.disabled}
            options={[
              { value: "", label: t("Use chat agent") },
              ...agents().map((agent) => {
                const place = agentPlace(agent, app.engines(), app.engineDiscovery.isOn);
                return {
                  value: agent.id,
                  label: agent.name || agent.id,
                  ...(place
                    ? {
                        hint: placeLabel(place),
                        hintIcon: () => <EngineMark name={place.name} size="sm" />,
                      }
                    : {}),
                };
              }),
              ...(props.agent &&
              !agents().some((agent) => agent.id === props.agent)
                ? [
                    {
                      value: props.agent,
                      label: t("{name} (unavailable)", { name: props.agent }),
                      disabled: true,
                    },
                  ]
                : []),
            ]}
            onChange={props.setAgent}
          />
        </label>
      </Show>
      <Show when={props.setEngine}>
        <label class="field">
          <span>{t("Engine")}</span>
          <Select
            aria-label={t("Engine")}
            value={engine()?.info?.id ?? engine()?.word ?? ""}
            disabled={props.disabled}
            options={[
              { value: "", label: "Pengby", icon: () => <Mark class="engine-option-mark" /> },
              ...app.engines().map((item) => {
                const state = agentPlace({ engine: item.id }, app.engines(), app.engineDiscovery.isOn)?.state;
                return {
                  value: item.id,
                  label: item.name,
                  icon: () => <EngineMark name={item.name} size="sm" />,
                  hint: state === "off" ? t("Off") : state === "missing" ? t("Not available") : undefined,
                };
              }),
              ...[engine()].flatMap((own) =>
                own && !own.info
                  ? [{ value: own.word, label: t("{name} (unavailable)", { name: own.word }), disabled: true }]
                  : [],
              ),
            ]}
            onOpen={() => app.askEngines()}
            onChange={(value) => props.setEngine?.(value)}
          />
        </label>
      </Show>
      <label class="field">
        <span>{t("Model")}</span>
        <ModelPicker
          aria-label={t("Model")}
          value={props.model}
          effort={props.variant}
          onEffortChange={props.setVariant}
          disabled={props.disabled}
          options={[
            {
              value: "",
              label: engine()
                ? t("{engine} default", { engine: engineName() })
                : t("Use chat model"),
              triggerIcon: engine()
                ? () => <EngineMark name={engineName()} size="sm" />
                : undefined,
              reasoningEfforts: engineEfforts(engine()?.info, engine()?.info?.model),
            },
            ...models(),
            ...(props.model &&
            !models().some((model) => model.value === props.model)
              ? [
                  engine()
                    ? // Its engine may know more models than it lists.
                      { value: props.model, label: props.model, reasoningEfforts: engineEfforts(engine()?.info) }
                    : {
                    value: props.model,
                    label: t("{name} (unavailable)", { name: currentName() }),
                    triggerIcon: () => (
                      <ProviderIcon
                        provider={parseModel(props.model)?.provider}
                      />
                    ),
                    disabled: true,
                  },
                ]
              : []),
          ]}
          onOpen={() => engine() && app.askEngines()}
          onChange={props.setModel}
        />
        <Show when={!models().length && !engine()}>
          <small class="muted">
            {t("Connect a provider to choose a specific model.")}
          </small>
        </Show>
      </label>
      <Show when={engineNote()}>
        <small class="muted field-span" role="status">
          {engineNote()}
        </small>
      </Show>
    </div>
  );
}
