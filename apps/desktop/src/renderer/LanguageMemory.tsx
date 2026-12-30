import { language, t } from "./i18n";
import { Show, createEffect, createSignal, on } from "solid-js";
import { useApp } from "./state";
import { Select } from "./Select";
import { SettingRow } from "./SettingRow";
import { shortPath } from "./transcript";
import { memoryChoice, memoryChoices, memorySize, usual, type LanguageSettingsValue } from "./language-memory";

/**
 * How much memory the language servers of a project may use together. The
 * choice is the connected server's and holds for every project; one a
 * project's own file sets stands above it, and the row says so.
 */
export function LanguageMemory() {
  const app = useApp();
  const supported = () => !!app.state.connection?.info.capabilities.includes("language-settings.v1");
  const [value, setValue] = createSignal<LanguageSettingsValue>();
  let generation = 0;
  async function request(input: Record<string, unknown>) {
    const connection = app.state.connection?.id;
    if (!connection || !supported()) return;
    const current = ++generation;
    const result = await window.haarness.api<{ data: LanguageSettingsValue }>(connection, "manageResource", [
      "language-settings",
      input,
    ]);
    if (current === generation && connection === app.state.connection?.id) setValue(result.data);
  }
  createEffect(
    on(
      () => app.state.connection?.id,
      () => {
        setValue(undefined);
        void app.run(() => request({ action: "get" }));
      },
    ),
  );
  const size = (limit: number) => (limit ? memorySize(limit, language()) : t("No limit"));
  return (
    <Show when={supported()}>
      <SettingRow
        title={t("Language server memory")}
        description={t(
          "The most memory a project's language servers may use together. Past it, Pengby stops those unused longest and starts them again when they are needed.",
        )}
      >
        <Show when={value()}>
          {(current) => (
            <Select
              aria-label={t("Language server memory")}
              value={memoryChoice(current())}
              onChange={(choice) =>
                app.run(() => request({ action: "set", maxMemoryMb: choice === usual ? null : Number(choice) }))
              }
              options={memoryChoices(current()).map((choice) =>
                choice === usual
                  ? { value: usual, label: t("Default ({value})", { value: size(current().inheritedMaxMemoryMb) }) }
                  : { value: choice, label: size(choice) },
              )}
            />
          )}
        </Show>
      </SettingRow>
      <Show when={value()?.source === "project" && value()}>
        {(current) => (
          <p class="muted" title={current().sourceFile ?? undefined}>
            {t("This project has its own limit, {value}, set in {file}.", {
              value: size(current().maxMemoryMb),
              file: shortPath(current().sourceFile ?? ""),
            })}
          </p>
        )}
      </Show>
    </Show>
  );
}
