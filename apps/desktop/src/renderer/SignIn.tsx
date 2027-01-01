import { Show, createSignal, onCleanup } from "solid-js";
import { t } from "./i18n";
import { Shimmer } from "./Shimmer";
import { Icon } from "./ui";
import "./account.css";

/** One sign-in to Pengby as the surface that started it follows it. */
export function createSignIn() {
  const [active, setActive] = createSignal(false);
  const [url, setUrl] = createSignal("");
  const [code, setCode] = createSignal("");
  const [copied, setCopied] = createSignal(false);
  let alive = true;
  // A cancel the user asked for is not a failure worth an alert.
  let cancelled = false;
  const off = window.haarness.onEvent((event) => {
    if (event.kind !== "menu") return;
    const data = event.data as { action?: string; url?: string; code?: string };
    if (data.action !== "account-login") return;
    setUrl(data.url ?? "");
    setCode(data.code ?? "");
  });
  onCleanup(() => {
    alive = false;
    off();
  });
  return {
    active,
    url,
    code,
    copied,
    /** Opens the browser and waits for it; `done` runs once signed in, still
     * as part of the wait. A failure is thrown, a cancel is not. */
    async start(done: () => Promise<void>, device = false) {
      cancelled = false;
      setActive(true);
      setUrl("");
      setCode("");
      try {
        try {
          await window.haarness.account({ action: "login", device });
        } catch (cause) {
          if (cancelled) return;
          throw cause;
        }
        await done();
      } finally {
        if (alive) setActive(false);
      }
    },
    cancel() {
      cancelled = true;
      void window.haarness.account({ action: "cancel" });
    },
    async copy() {
      await navigator.clipboard.writeText(url());
      setCopied(true);
      setTimeout(() => alive && setCopied(false), 1600);
    },
  };
}

/** Shown while the person finishes in the browser: the link again, the code
 * to compare, and a way out. */
export function SignInWaiting(props: { flow: ReturnType<typeof createSignIn> }) {
  return (
    <div class="account-waiting" role="status">
      <Shimmer class="account-waiting-label" active>
        {t("Waiting for you to finish in your browser…")}
      </Shimmer>
      <Show when={props.flow.code()}>
        <p class="account-code">
          <span class="muted">{t("Your code")}</span>
          <strong>{props.flow.code()}</strong>
        </p>
      </Show>
      <div class="account-waiting-actions">
        <Show when={props.flow.url()}>
          <button onClick={() => void window.haarness.openExternal(props.flow.url())}>
            <Icon name="external" size="sm" />
            {t("Open sign-in page")}
          </button>
          <button onClick={() => void props.flow.copy()}>
            <Icon name={props.flow.copied() ? "check" : "copy"} size="sm" />
            {props.flow.copied() ? t("Copied") : t("Copy link")}
          </button>
        </Show>
        <button class="account-waiting-cancel" onClick={() => props.flow.cancel()}>
          {t("Cancel")}
        </button>
      </div>
    </div>
  );
}
