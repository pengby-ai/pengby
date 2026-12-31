import { formatNumber, t } from "./i18n";
import { createTooltip } from "./tooltip";
import { Icon } from "./ui";

/** The title bar's "2 in background": the open chat's work in the background,
 * and the way to its list. */
export function BackgroundPill(props: { count: number; active: boolean; onPress: () => void }) {
  let pill!: HTMLButtonElement;
  const tooltip = createTooltip(() => pill, () => ({ title: t("Still running") }));
  return (
    <>
      <button
        ref={pill}
        type="button"
        class="background-pill"
        classList={{ active: props.active }}
        aria-pressed={props.active}
        aria-describedby={tooltip.describedBy()}
        {...tooltip.handlers}
        onClick={() => {
          tooltip.close();
          props.onPress();
        }}
      >
        <Icon name="running" size="sm" />
        <span>{t("{count} in background", { count: formatNumber(props.count) })}</span>
      </button>
      {tooltip.view()}
    </>
  );
}
