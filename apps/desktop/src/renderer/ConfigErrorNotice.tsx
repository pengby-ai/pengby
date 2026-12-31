import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { errorsKey, settingsFileName } from "./config-errors";
import { revealLabel } from "./FolderPicker";
import { t } from "./i18n";
import { PathText } from "./SettingRow";
import { useApp } from "./state";
import { Button, Icon } from "./ui";

/** The errors put away with Dismiss. Shared, as the notice moves between the
 * window and an open Settings. */
const [dismissed, setDismissed] = createSignal("");

/** Names the settings file that stopped parsing and where, in the corner and
 * out of the way: work goes on with the settings from before. It goes by
 * itself once the file reads again. */
export function ConfigErrorNotice() {
  const app = useApp();
  const errors = () => app.state.connection?.info.configErrors ?? [];
  const key = createMemo(() => errorsKey(errors()));
  // Fixed: the same mistake made again is news.
  createEffect(() => {
    if (!key()) setDismissed("");
  });
  const local = () => !app.state.connection?.remote;
  return (
    <Show when={errors().length && dismissed() !== key()}>
      <section class="config-notice" role="status" aria-label={t("Settings file problem")}>
        <Icon name="alert" size="sm" />
        <div class="config-notice-body">
          <For each={errors()}>
            {(error) => (
              <div class="config-notice-file">
                <strong>
                  {error.path
                    ? t("{file} cannot be read", { file: settingsFileName(error.path) })
                    : t("New settings are not in use")}
                </strong>
                <Show when={error.path}>
                  {(path) => (
                    <div class="config-notice-path">
                      <PathText path={path()} local={local()} />
                    </div>
                  )}
                </Show>
                <Show when={error.message}>
                  <p class="config-notice-reason" dir="auto">
                    {error.message}
                  </p>
                </Show>
              </div>
            )}
          </For>
          <p class="muted">{t("Your last working settings stay in use until this is fixed.")}</p>
          <div class="config-notice-actions">
            <Show when={local() && errors().find((error) => error.path)?.path}>
              {(path) => (
                <button
                  type="button"
                  onClick={() => {
                    const connection = app.state.connection?.id;
                    if (connection) void app.run(() => window.haarness.reveal(connection, path()));
                  }}
                >
                  {revealLabel(app.state.platform)}
                </button>
              )}
            </Show>
            <Show when={!app.state.settings}>
              <button type="button" onClick={() => void app.run(() => app.openSettings("general"))}>
                {t("Open settings")}
              </button>
            </Show>
          </div>
        </div>
        <Button icon="close" size="sm" label={t("Dismiss")} onClick={() => setDismissed(key())} />
      </section>
    </Show>
  );
}
