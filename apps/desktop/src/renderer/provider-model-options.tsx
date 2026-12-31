import type { EngineInfo, ModelInfo, ProviderInfo } from "@haarness/sdk";
import { Show } from "solid-js";
import { modelName } from "../model-names";
import { cloudModelMaker } from "../provider-brands";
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
/** Pengby Cloud, whose models come from many makers and which knows what the
 * account's plan pays for. */
const CLOUD = "haarness";
/** A model's row in its provider's group. */
function modelRow(provider: ProviderInfo, model: string, providers: ProviderInfo[]) {
  const maker = provider.id === CLOUD ? cloudModelMaker(model) : undefined;
  return {
    value: `${provider.id}/${model}`,
    label: modelName(provider.id, model, providers),
    group: provider.name || provider.id,
    ...(maker && { icon: () => <ProviderIcon provider={maker} size="sm" /> }),
    triggerIcon: () => <ProviderIcon provider={maker ?? provider.id} size={maker ? "sm" : undefined} />,
    groupIcon: () => <ProviderIcon provider={provider.id} size="sm" />,
  };
}
/** The models a Pass pays for, in the Pass's order. The one Cloud lists first
 * is the one it recommends, and stays first. */
function passOrder(models: ModelInfo[]): ModelInfo[] {
  const rank = (model: ModelInfo) =>
    model === models[0] ? -1 : (model.passRank ?? Number.MAX_SAFE_INTEGER);
  return models
    .filter((model) => model.includedInPlan === true)
    .sort((a, b) => rank(a) - rank(b));
}
/** Pengby Cloud's models. On a plan that pays for some of them only (a Pass),
 * those come first in a group of their own and the rest follow as Extra
 * usage. Everywhere else they are one group; short of a plan that pays for
 * all of them, a quiet tag tells which ones a Pass would include. */
function cloudModelOptions(cloud: ProviderInfo, providers: ProviderInfo[]): ModelOption[] {
  const { models } = cloud;
  const covered = models.every((model) => model.includedInPlan === true);
  const curated =
    !covered &&
    models.some((model) => model.includedInPlan === true) &&
    models.some((model) => model.includedInPlan === false);
  const row = (model: ModelInfo, more: Partial<ModelOption>): ModelOption => ({
    ...modelRow(cloud, model.id, providers),
    hint: model.region === "global" ? t("Global region") : undefined,
    reasoningEfforts: reasoningLevels(model.reasoningEfforts),
    ...more,
  });
  if (!curated)
    return models.map((model) =>
      row(model, { tag: !covered && model.passModel ? t("Pass") : undefined }),
    );
  return [
    ...passOrder(models).map((model) =>
      row(model, { group: t("Included in your Pass"), tag: t("Included") }),
    ),
    ...models
      .filter((model) => model.includedInPlan !== true)
      .map((model) =>
        row(model, { group: t("Pengby Cloud · Extra usage"), tag: t("Extra usage") }),
      ),
  ];
}
export function providerModelOptions(
  providers: ProviderInfo[],
): ModelOption[] {
  return providers
    .filter((provider) => provider.authenticated)
    .flatMap((provider) =>
      provider.id === CLOUD
        ? cloudModelOptions(provider, providers)
        : provider.models.map((model) => ({
            ...modelRow(provider, model.id, providers),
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
/** `options` with the chat's model `value` kept in view, first of its
 * provider's with a quiet note, when that provider no longer lists it.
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
    ...modelRow(provider, key.model, providers),
    hint: t("no longer listed"),
    reasoningEfforts: [...REASONING_SCALE],
  };
  // By its rows, as a Pass groups Pengby Cloud's under names of their own.
  const at = options.findIndex((option) => String(option.value).startsWith(`${provider.id}/`));
  return at < 0
    ? [kept, ...options]
    : [...options.slice(0, at), kept, ...options.slice(at)];
}
