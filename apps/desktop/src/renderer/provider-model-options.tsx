import type { EngineInfo, ProviderInfo } from "@haarness/sdk";
import { Show } from "solid-js";
import { modelName } from "../model-names";
import { EngineMark } from "./EngineMark";
import {
  ENGINE_CHOICE,
  engineModelValue,
  needsSignIn,
  quotaPercent,
  tightestQuota,
} from "./engines";
import { ProviderIcon } from "./ProviderIcon";
import type { SelectOption } from "./Select";
import { t } from "./i18n";
import { Shimmer } from "./Shimmer";
import { unlistedModel } from "./model-selection";
import { REASONING_SCALE, reasoningLevels } from "./reasoning";

export interface ModelOption extends SelectOption {
  reasoningEfforts?: string[];
  /** Its engine is still being asked what it offers. */
  pending?: boolean;
}
export function providerModelOptions(
  providers: ProviderInfo[],
): ModelOption[] {
  return providers
    .filter((provider) => provider.authenticated)
    .flatMap((provider) =>
      provider.models.map((model) => ({
        value: `${provider.id}/${model.id}`,
        label: modelName(provider.id, model.id, providers),
        group: provider.name || provider.id,
        triggerIcon: () => <ProviderIcon provider={provider.id} />,
        groupIcon: () => <ProviderIcon provider={provider.id} size="sm" />,
        reasoningEfforts: reasoningLevels(model.reasoningEfforts),
      })),
    );
}
/** What to know of an engine before choosing it: that its models are on the
 * way or it waits for a sign-in, else how much of its plan is used, when it
 * says. */
function EngineNote(props: { engine: EngineInfo; pending?: boolean }) {
  const quota = () => tightestQuota(props.engine);
  return (
    <span class="engine-note">
      {props.pending ? (
        <Shimmer>{t("Loading models…")}</Shimmer>
      ) : needsSignIn(props.engine) ? (
        <>
          <span class="engine-dot" data-tone="waiting" aria-hidden="true" />
          {t("Sign in needed")}
        </>
      ) : (
        <Show when={quota()}>
          {(quota) => (
            <span class="engine-quota" title={quota().label}>
              {t("{percent}% used", { percent: quotaPercent(quota()) })}
            </span>
          )}
        </Show>
      )}
    </span>
  );
}
/** The models of external engines, each engine a group, after one row that
 * leaves the model to the engine. `current` is the model the chat has, kept
 * in view when its engine does not list it (yet), and `asked` says whether an
 * engine is being asked for its models now. */
export function engineModelOptions(
  engines: EngineInfo[],
  current?: { engine: string; model: string; name: string },
  asked: (engine: string) => boolean = () => false,
): ModelOption[] {
  const listed = [...engines];
  return [
    ...listed,
    // The chat's own engine, off now or gone from the list.
    ...(current && !listed.some((engine) => engine.id === current.engine)
      ? [{ id: current.engine, name: current.name } as EngineInfo]
      : []),
  ].flatMap((engine) => {
    const pending = asked(engine.id);
    const row = (model: string, label: string, efforts?: string[], hint?: string): ModelOption => ({
      value: engineModelValue(engine.id, model),
      label,
      hint,
      group: engine.name,
      triggerIcon: () => <EngineMark name={engine.name} size="sm" />,
      groupIcon: () => <EngineMark name={engine.name} size="sm" />,
      groupNote: () => <EngineNote engine={engine} pending={pending} />,
      reasoningEfforts: reasoningLevels(efforts),
      pending,
    });
    const models = engine.models ?? [];
    const own = models.find((model) => model.id === engine.defaultModel);
    const rows = [
      row(ENGINE_CHOICE, t("{engine} default", { engine: engine.name }), own?.reasoningEfforts, own?.id === ENGINE_CHOICE ? undefined : own?.name),
      ...models
        .filter((model) => model.id !== ENGINE_CHOICE)
        .map((model) => row(model.id, model.name || model.id, model.reasoningEfforts)),
    ];
    const kept = current?.engine === engine.id ? current.model : ENGINE_CHOICE;
    return rows.some((item) => item.value === engineModelValue(engine.id, kept))
      ? rows
      : [rows[0], row(kept, kept), ...rows.slice(1)];
  });
}
/** `options` with the chat's model `value` kept in view, first in its
 * provider's group with a quiet note, when that provider no longer lists it.
 * Every reasoning level stays on offer for it; the server fits the one
 * chosen. */
export function withUnlistedModel(
  options: ModelOption[],
  providers: ProviderInfo[],
  value: string,
): ModelOption[] {
  const key = unlistedModel(providers, value);
  const provider = key && providers.find((p) => p.id === key.provider);
  if (!key || !provider) return options;
  const kept: ModelOption = {
    value,
    label: modelName(key.provider, key.model, providers),
    hint: t("no longer listed"),
    group: provider.name || provider.id,
    triggerIcon: () => <ProviderIcon provider={provider.id} />,
    groupIcon: () => <ProviderIcon provider={provider.id} size="sm" />,
    reasoningEfforts: [...REASONING_SCALE],
  };
  const at = options.findIndex((option) => option.group === kept.group);
  return at < 0
    ? [kept, ...options]
    : [...options.slice(0, at), kept, ...options.slice(at)];
}
