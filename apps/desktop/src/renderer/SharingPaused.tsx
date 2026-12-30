import { Show, type JSX } from "solid-js";
import { t } from "./i18n";
import type { ApprovalChoice } from "./remote-access";
import "./remote-control.css";

/**
 * What a person reads while Yolo holds sharing back, with the one press that
 * lets it go on. The same words under the title bar's remote access control,
 * where `computer` is what cannot be reached, and in a chat's Remote control
 * dialog.
 */
export function SharingPaused(props: {
  computer?: boolean;
  /** The mode being switched to. */
  busy?: ApprovalChoice | "";
  disabled?: boolean;
  onSwitch: (mode: ApprovalChoice) => void;
  /** The way out that ends sharing instead. */
  children?: JSX.Element;
}) {
  const label = (mode: ApprovalChoice) => {
    if (props.busy === mode) return mode === "auto" ? t("Switching to Auto…") : t("Switching to Review…");
    return mode === "auto" ? t("Switch to Auto") : t("Switch to Review");
  };
  return (
    <div class="sharing-paused" aria-busy={!!props.busy}>
      <p class="sharing-paused-title">
        <span class="remote-dot" aria-hidden="true" />
        {t("Sharing is paused")}
      </p>
      <p class="sharing-paused-why">
        {props.computer
          ? t("Yolo approves every request without asking, so nobody can reach this computer from elsewhere until approvals are on Auto or Review.")
          : t("Yolo approves every request without asking, so nobody can reach this chat from elsewhere until approvals are on Auto or Review.")}
      </p>
      <div class="sharing-paused-actions">
        <button
          type="button"
          class="primary"
          disabled={props.disabled || !!props.busy}
          onClick={() => props.onSwitch("auto")}
        >
          {label("auto")}
        </button>
        <button
          type="button"
          disabled={props.disabled || !!props.busy}
          onClick={() => props.onSwitch("review")}
        >
          {label("review")}
        </button>
        <Show when={props.children}>{props.children}</Show>
      </div>
    </div>
  );
}
