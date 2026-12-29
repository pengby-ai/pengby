import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { engineRef, engineSwitch, limitHolds } from "./engines";
import { resetTime } from "./EngineSettings";
import { t } from "./i18n";
import { MenuButton, type MenuAction } from "./MenuButton";
import { useApp } from "./state";
import { Button, Icon } from "./ui";

/** The longest wait a timer can be set for. */
const LONGEST = 2 ** 31 - 1;

/** Says that the open chat's engine has used up an allowance, when it starts
 * over, and where the chat can go on meanwhile. Gone once it has started
 * over, the chat is elsewhere, or a later reply came through. */
export function EngineLimitBanner(props: {
  /** What Pengby's own agent would answer with, when it can. */
  native?: { provider: string; model: string };
}) {
  const app = useApp();
  const thread = () => app.state.threads.find((item) => item.id === app.state.selected);
  const [now, setNow] = createSignal(Date.now());
  const limit = () => {
    const value = app.state.limits?.[app.state.selected];
    return limitHolds(value, thread(), now()) ? value : undefined;
  };
  createEffect(() => {
    const reset = Date.parse(app.state.limits?.[app.state.selected]?.resetAt ?? "");
    setNow(Date.now());
    if (Number.isNaN(reset) || reset <= Date.now()) return;
    const timer = setTimeout(() => setNow(Date.now()), Math.min(reset - Date.now() + 500, LONGEST));
    onCleanup(() => clearTimeout(timer));
  });
  /** Another account of the same engine goes on with the session itself;
   * anything else is a handoff, which its dialog explains first. */
  const choices = (): MenuAction[] => {
    const chat = thread();
    if (!chat) return [];
    return [
      ...app
        .enabledDirectEngines()
        .filter((engine) => engine.id !== limit()?.engineId)
        .map((engine): MenuAction => {
          const goesOn = engineSwitch(chat, engine.id, app.engines()) === "continue";
          return {
            label: engine.name,
            detail: goesOn ? t("Goes on with this session") : undefined,
            run: () =>
              goesOn
                ? void app.run(async () => {
                    await app.api("updateThread", chat.id, { engine: engineRef(engine) });
                    await app.refresh();
                  })
                : app.set("handoff", { thread: chat.id, engine: engine.id }),
          };
        }),
      ...(props.native
        ? [{ label: "Pengby", run: () => app.set("handoff", { thread: chat.id, engine: "", ...props.native }) }]
        : []),
    ];
  };
  return (
    <Show when={limit()}>
      {(value) => (
        <div class="engine-limit" role="status">
          <Icon name="clock" size="sm" />
          <p dir="auto">
            {value().message}
            <Show when={value().resetAt && resetTime(value().resetAt!, now())}>
              {(time) => <span class="engine-limit-reset"> {t("Resets {date}", { date: time() })}</span>}
            </Show>
          </p>
          <Show when={choices().length}>
            <MenuButton
              class="engine-limit-switch"
              label={t("Switch engine")}
              text={t("Switch engine")}
              disabled={app.state.turns.some((turn) => turn.threadId === app.state.selected)}
              items={choices()}
            />
          </Show>
          <Button
            icon="close"
            size="sm"
            label={t("Dismiss")}
            onClick={() => app.set("limits", app.state.selected, undefined!)}
          />
        </div>
      )}
    </Show>
  );
}
