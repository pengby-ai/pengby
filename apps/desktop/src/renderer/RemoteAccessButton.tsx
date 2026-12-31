import { Show, createEffect, createSignal, createUniqueId, on, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { t } from "./i18n";
import { Button } from "./ui";
import { useApp } from "./state";
import { floatingBox, onNativeArea } from "./native-area";
import {
  accessDetail,
  accessStatus,
  accessWord,
  approvalsChanged,
  endRemoteAccess,
  explainRemoteAccess,
  leaveYolo,
  pressRemoteAccess,
  remoteAccess,
  watchRemoteAccess,
} from "./remote-access";
import { SharingPaused } from "./SharingPaused";
import "./remote-control.css";

/**
 * The title bar's remote access control: one press makes this whole
 * computer reachable from the Pengby app on a phone and from any browser
 * signed in to the same account, another press ends that. The dot says it
 * is on (green), on its way (pulsing), or red after a problem or while Yolo
 * holds it back; a press then says why and offers the way on.
 */
export function RemoteAccessButton() {
  const app = useApp();
  onMount(watchRemoteAccess);
  createEffect(
    on(() => app.state.connection?.info.defaultApprovalMode, approvalsChanged, { defer: true }),
  );
  let holder!: HTMLSpanElement;
  const noticeId = createUniqueId();
  const state = () => accessStatus(remoteAccess.access, remoteAccess.busy);
  /** What assistive technology hears beside the name; off is said by the
   * button not being pressed. */
  const description = () => {
    const access = remoteAccess.access;
    switch (state()) {
      case "off":
      case "signed_out":
        return undefined;
      case "on": {
        const on = t("On. Your phone and any browser signed in to Pengby can open {computer}.", {
          computer: access?.computer ?? t("This computer"),
        });
        return access?.organization
          ? `${on} ${t("Members of {organization} can open it too.", { organization: access.organization })}`
          : on;
      }
      default:
        return accessDetail(state(), access);
    }
  };
  const control = () => holder.querySelector("button")!;
  return (
    <span class="remote-access-holder" ref={holder}>
      <Button
        icon="remote"
        class={`remote-access ${state()}`}
        label={t("Remote access")}
        tip={{
          title: `${t("Remote access")} · ${accessWord(state())}`,
          detail: accessDetail(state(), remoteAccess.access),
        }}
        active={state() === "on" || state() === "connecting" || state() === "blocked"}
        dot={state() !== "off" && state() !== "signed_out" && state() !== "stopping"}
        description={description()}
        popup={state() === "blocked" ? { open: remoteAccess.explaining, id: noticeId } : undefined}
        onClick={() => pressRemoteAccess(app.notify)}
      />
      <Show when={remoteAccess.explaining}>
        <PausedNotice id={noticeId} anchor={control} />
      </Show>
    </span>
  );
}

/** Under the control: why this computer cannot be reached now, and the one
 * press that lets sharing go on. */
function PausedNotice(props: { id: string; anchor: () => HTMLElement }) {
  const app = useApp();
  const width = 336;
  const [place, setPlace] = createSignal({ left: 0, top: 0, width });
  let notice!: HTMLDivElement;
  /** The control gets the keyboard back, unless a press elsewhere closed it. */
  let giveBack = true;
  const close = (focus = true) => {
    giveBack = focus;
    explainRemoteAccess(false);
  };
  onMount(() => {
    const position = () => {
      const anchor = props.anchor().getBoundingClientRect();
      const box = floatingBox(anchor, width, 240);
      setPlace({ left: box.left, top: anchor.bottom + 6, width: box.width });
    };
    const away = (event: Event) => {
      const target = event.target as Node;
      if (!notice.contains(target) && !props.anchor().contains(target)) close(false);
    };
    position();
    notice.querySelector<HTMLButtonElement>("button")?.focus({ preventScroll: true });
    document.addEventListener("pointerdown", away);
    document.addEventListener("focusin", away);
    window.addEventListener("resize", position);
    onCleanup(onNativeArea(position));
    onCleanup(() => {
      if (giveBack) props.anchor().focus({ preventScroll: true });
      document.removeEventListener("pointerdown", away);
      document.removeEventListener("focusin", away);
      window.removeEventListener("resize", position);
    });
  });
  const mode = () => (remoteAccess.busy === "auto" || remoteAccess.busy === "review" ? remoteAccess.busy : "");
  return (
    <Portal>
      <div
        ref={notice}
        id={props.id}
        class="popover sharing-notice"
        role="dialog"
        aria-label={t("Remote access")}
        style={{ left: place().left + "px", top: place().top + "px", width: place().width + "px" }}
        onKeyDown={(event) => {
          if (event.key !== "Escape") return;
          event.preventDefault();
          event.stopPropagation();
          close();
        }}
      >
        <SharingPaused
          computer
          busy={mode()}
          disabled={!!remoteAccess.busy}
          onSwitch={(next) => void leaveYolo(next, app.notify)}
        >
          <button
            type="button"
            class="sharing-paused-end"
            disabled={!!remoteAccess.busy}
            onClick={() => {
              close();
              void endRemoteAccess(app.notify);
            }}
          >
            {t("Turn off remote access")}
          </button>
        </SharingPaused>
        <div class="sharing-notice-footer">
          <button
            type="button"
            class="settings-link"
            onClick={() => {
              close(false);
              void app.openSettings("remote");
            }}
          >
            {t("Remote access settings…")}
          </button>
        </div>
      </div>
    </Portal>
  );
}
