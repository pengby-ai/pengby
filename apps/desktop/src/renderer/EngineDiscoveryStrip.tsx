import { createSignal } from "solid-js";
import { EngineMark } from "./EngineMark";
import { t } from "./i18n";
import { KeyedRows } from "./keyed-rows";
import { useApp } from "./state";
import { Button, Icon } from "./ui";

/** As long as `.engine-strip` takes to fade. */
const FADE = 160;

/** Under the message box of an empty new chat: the engines found signed in
 * and on by themselves, each turned off or back on with one press. It asks
 * for nothing, and is gone for good once dismissed or a message is sent. */
export function EngineDiscoveryStrip(props: {
  /** Puts the keyboard back in the message box, once the strip has gone from
   * under it. */
  refocus: () => void;
}) {
  const app = useApp();
  const found = app.engineDiscovery;
  const [leaving, setLeaving] = createSignal(false);
  function dismiss() {
    if (leaving()) return;
    setLeaving(true);
    props.refocus();
    void found.acknowledge(undefined, new Promise((done) => setTimeout(done, FADE)));
  }
  return (
    <div class="engine-strip" classList={{ leaving: leaving() }} role="group" aria-label={t("Ready on this computer")}>
      <span class="engine-strip-label" aria-hidden="true">{t("Ready on this computer")}</span>
      <div class="engine-chips">
        <KeyedRows
          keys={found.engines().map((engine) => engine.id)}
          find={(id) => found.engines().find((item) => item.id === id)}
        >
          {(engine, id) => (
            <button
              type="button"
              class="engine-chip"
              role="checkbox"
              aria-checked={found.isOn(engine())}
              aria-busy={found.isChanging(id) || undefined}
              title={found.isOn(engine()) ? t("Turn off") : t("Turn on")}
              onClick={() => void app.run(() => found.toggle(engine()))}
            >
              <EngineMark name={engine().name} size="sm" />
              <bdi>{engine().name}</bdi>
              <Icon name="check" size="xs" class="engine-chip-check" />
            </button>
          )}
        </KeyedRows>
      </div>
      <div class="engine-strip-end">
        <button
          type="button"
          class="engine-strip-manage"
          onClick={() => {
            dismiss();
            void app.run(() => app.openSettings("engines"));
          }}
        >
          {t("Manage")}
        </button>
        <Button icon="close" size="sm" label={t("Dismiss")} onClick={dismiss} />
      </div>
    </div>
  );
}
