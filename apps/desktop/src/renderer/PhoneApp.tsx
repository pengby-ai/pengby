import { Show } from "solid-js";
import { t } from "./i18n";
import { IOS_APP_QR, MOBILE_APPS, openStore } from "./mobile-apps";
import { QrCode } from "./QrCode";
import { useApp } from "./state";
import { Icon } from "./ui";
import "./remote-control.css";

/** What Search and links call the card below (`data-setting`). */
export const PHONE_APP_SETTING = "Pengby for iPhone";

/** Where the Android app stands: on its way, or a link to its store page. */
export function AndroidApp() {
  const app = useApp();
  const android = MOBILE_APPS.android;
  return (
    <p class="phone-app-android">
      <span>{android.platform}</span>
      <span aria-hidden="true">·</span>
      <Show when={android.url} fallback={<span>{t("Coming soon")}</span>}>
        <button type="button" class="settings-link" onClick={() => app.run(() => openStore(android))}>
          {android.store}
        </button>
      </Show>
    </p>
  );
}

/**
 * Settings › Remote access: the iPhone app, as a button for this computer's
 * browser and as a code for the phone's camera.
 */
export function PhoneAppCard() {
  const app = useApp();
  return (
    <section class="access-card phone-app" aria-label={t("Pengby for iPhone")} data-setting={PHONE_APP_SETTING}>
      <div class="phone-app-about">
        <span class="access-card-icon" aria-hidden="true">
          <Icon name="phone" size="lg" />
        </span>
        <div class="access-card-text">
          <h4>{t("Pengby for iPhone")}</h4>
          <p>{t("Follow chats, review diffs and approve steps from your phone.")}</p>
          <button type="button" onClick={() => app.run(() => openStore(MOBILE_APPS.ios))}>
            {t("Download on the App Store")}
            <Icon name="external" size="sm" />
          </button>
          <AndroidApp />
        </div>
      </div>
      <figure class="phone-app-code">
        <QrCode rows={IOS_APP_QR} label={t("QR code for Pengby in the App Store")} />
        <figcaption>{t("Scan on iPhone")}</figcaption>
      </figure>
    </section>
  );
}
