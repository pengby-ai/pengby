import { Show, createEffect, createSignal, onCleanup } from "solid-js";
import { errorLine, splitAround, t } from "./i18n";
import { cancelled } from "./error-text";
import { Button, Icon } from "./ui";
import { settled, type BillingState, type Checkout, type PriceList } from "../billing";

const [prices, setPrices] = createSignal<PriceList>();
const [pricesMissing, setPricesMissing] = createSignal(false);
/** What Cloud sells, as last read, and whether the last read failed. */
export { prices, pricesMissing };
let reading: Promise<void> | undefined;
/** Reads the price list, signed in or not. The one read before stays meanwhile, and when this read fails. */
export function loadPrices() {
  reading ??= window.haarness
    .account({ action: "plans" })
    .then(
      (list: PriceList) => {
        const known = Array.isArray(list?.plans) && Array.isArray(list.topups);
        if (known) setPrices(list);
        setPricesMissing(!known);
      },
      () => {
        setPricesMissing(true);
      },
    )
    .finally(() => (reading = undefined));
  return reading;
}

type Purchase = (
  | { action: "checkout"; kind: "subscription"; planCode: string; interval: "month" | "year"; seats?: number }
  | { action: "checkout"; kind: "topup"; topupCode: string }
  | { action: "checkout"; kind: "trial" }
  | { action: "billing-portal" }
) & { expectedAccountId?: string };

/** Opens Stripe in the browser, one page at a time, and remembers that the
 * rest happens there until `summary` shows what came of it. A page with
 * buttons in several places says with `place` where one was pressed, for the
 * note to stand beside it. */
export function createCheckout(summary: () => BillingState["summary"]) {
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  const [opened, setOpened] = createSignal<Checkout>();
  const [place, setPlace] = createSignal("");
  let alive = true;
  onCleanup(() => (alive = false));
  createEffect(() => {
    const checkout = opened();
    if (checkout && settled(checkout, summary())) setOpened(undefined);
  });
  return {
    busy,
    error,
    opened,
    place,
    async open(purchase: Purchase, from = "") {
      // A second press would open a second session beside the first.
      if (busy()) return;
      const before = summary();
      setBusy(true);
      setPlace(from);
      setError("");
      setOpened(undefined);
      try {
        await window.haarness.account(purchase);
        if (alive) setOpened({ kind: purchase.action === "checkout" ? purchase.kind : "portal", before });
      } catch (cause) {
        if (alive && !cancelled(cause)) setError(errorLine(cause));
      } finally {
        if (alive) setBusy(false);
      }
    },
    /** Puts the note away, for a person who left Stripe's page without finishing. */
    clear() {
      setOpened(undefined);
      setError("");
    },
  };
}

/** Where a checkout opened from `place` stands: why it did not open, or that the browser has it now. */
export function CheckoutNote(props: { checkout: ReturnType<typeof createCheckout>; place?: string }) {
  return (
    <Show when={props.checkout.place() === (props.place ?? "")}>
      <Show when={props.checkout.error()}>
        <p class="form-error" role="alert">{props.checkout.error()}</p>
      </Show>
      <Show when={props.checkout.opened()}>
        {(opened) => (
          <p class="checkout-note" role="status" data-testid="checkout-note">
            <Icon name="external" size="sm" />
            <span>
              {opened().kind === "portal"
                ? t("Stripe is open in your browser. What you change there shows here automatically.")
                : opened().kind === "topup"
                  ? t("Finish checkout in your browser. Your credits will appear here automatically.")
                  : t("Finish checkout in your browser. Your plan and models will update here automatically.")}
            </span>
            <Button icon="close" size="sm" label={t("Dismiss")} onClick={props.checkout.clear} />
          </p>
        )}
      </Show>
    </Show>
  );
}

/** What a person agrees to by paying. Stripe's page does not say it, so it
 * stands beside every button that leads there to buy. */
export function CheckoutConsent() {
  return (
    <p class="checkout-consent" data-testid="checkout-consent">
      {splitAround(
        t("By continuing to payment you agree to the {terms} and ask us to start the service immediately. You keep a 14-day right of withdrawal for anything you have not used yet."),
        () => (
          <button
            type="button"
            class="checkout-terms"
            onClick={() => void window.haarness.account({ action: "web", page: "terms" }).catch(() => {})}
          >
            {t("Terms of service")}
          </button>
        ),
        "{terms}",
      )}
    </p>
  );
}
