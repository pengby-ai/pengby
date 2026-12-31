import { Show, onMount } from "solid-js";
import { SettingRow as Row } from "./SettingRow";
import { SharingPaused } from "./SharingPaused";
import { t } from "./i18n";
import {
  accessDetail,
  accessPill,
  accessStatus,
  accessWanted,
  leaveYolo,
  remoteAccess,
  setRemoteAccess,
  watchRemoteAccess,
} from "./remote-access";
import { useApp } from "./state";
import { Icon } from "./ui";
import "./remote-control.css";

/**
 * The Remote access settings pane: whether this computer can be opened from a
 * phone or a browser, under which name, and how. It shows and changes the
 * same state as the title bar's control (remote-access.ts), and works with no
 * project open or with another computer's in the window, since access belongs
 * to this computer and its account.
 */
export function RemoteAccessSettings() {
  const app = useApp();
  onMount(watchRemoteAccess);
  const access = () => remoteAccess.access;
  const status = () => accessStatus(access(), remoteAccess.busy);
  /** Leaving Yolo is under way, to the mode it names. */
  const mode = () => (remoteAccess.busy === "auto" || remoteAccess.busy === "review" ? remoteAccess.busy : "");
  return (
    <div class="remote-access-settings">
      <p class="muted">
        {t("Use this computer's projects, chats and terminal from Pengby on your phone, or from any browser.")}
      </p>
      <section class="access-card" aria-label={t("This computer")}>
        <span class="access-card-icon" aria-hidden="true">
          <Icon name="remote" size="lg" />
        </span>
        <div class="access-card-text">
          <h3><bdi>{access()?.computer ?? t("This computer")}</bdi></h3>
          <p role={status() === "error" ? "alert" : undefined} classList={{ failed: status() === "error" }}>
            {accessDetail(status(), access())}
          </p>
        </div>
        <span class={`access-pill ${status()}`} role="status">
          <span class="remote-dot" aria-hidden="true" />
          {accessPill(status())}
        </span>
      </section>
      <Show when={status() === "blocked"}>
        <div class="access-paused">
          <SharingPaused
            computer
            busy={mode()}
            disabled={!!remoteAccess.busy}
            onSwitch={(next) => void leaveYolo(next, app.notify)}
          />
        </div>
      </Show>
      <Row
        title="Allow remote access"
        description="Your phone and any browser signed in to your account can open this computer. It stays as you set it, also after a restart."
      >
        <Show
          when={status() !== "signed_out"}
          fallback={
            <button type="button" class="primary" onClick={() => setRemoteAccess(true, app.notify)}>
              {t("Sign in")}
            </button>
          }
        >
          <input
            type="checkbox"
            role="switch"
            aria-label={t("Allow remote access")}
            checked={accessWanted()}
            disabled={!!remoteAccess.busy}
            onChange={(event) => setRemoteAccess(event.currentTarget.checked, app.notify)}
          />
        </Show>
      </Row>
      <h3>{t("On your other devices")}</h3>
      <Row
        title="On your phone"
        description="Open Pengby, sign in to the same account and choose this computer."
      >
        {null}
      </Row>
      <Row
        title="In a browser"
        description="Open Pengby Cloud, sign in to the same account and choose this computer."
      >
        <button type="button" onClick={() => app.run(() => window.haarness.account({ action: "web" }))}>
          {t("Open Pengby Cloud")}
        </button>
      </Row>
    </div>
  );
}
