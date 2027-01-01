import { Show, type ParentProps } from "solid-js";
import { isModelRunner, isRouterConnection, providerBrand } from "../provider-brands";
import { RunnerMark } from "./brand";
import { Icon, type IconName, type IconSize } from "./icons";
import "./provider-icons.css";

// Static, bundled assets only. Never fetch a logo from a configured endpoint.
const assets = import.meta.glob<string>("../assets/providers/*.svg", {
  eager: true,
  query: "?url",
  import: "default",
});

export function ProviderIcon(props: {
  provider?: string | null;
  size?: IconSize;
}) {
  const brand = () => providerBrand(props.provider);
  /** What Pengby's own providers and unknown ones are drawn as. The runner has
   * brand artwork of its own, so it names no icon. */
  const own = (): { mark: string; icon?: IconName } =>
    isRouterConnection(props.provider)
      ? { mark: "router", icon: "layers" }
      : isModelRunner(props.provider)
        ? { mark: "runner" }
        : { mark: "generic", icon: "cloud" };
  const url = () => assets[`../assets/providers/${brand()}.svg`];
  return (
    <span
      class="provider-icon"
      data-provider-icon={brand() ?? own().mark}
      data-size={props.size ?? "md"}
      aria-hidden="true"
    >
      <Show
        when={url()}
        fallback={
          <Show when={own().icon} fallback={<RunnerMark />}>
            {(icon) => <Icon name={icon()} size={props.size ?? "md"} />}
          </Show>
        }
      >
        <span
          class="provider-icon-mask"
          style={{ "mask-image": `url("${url()}")` }}
        />
      </Show>
    </span>
  );
}

export function ProviderLabel(
  props: ParentProps<{ provider?: string | null; size?: IconSize }>,
) {
  return (
    <span class="provider-label">
      <ProviderIcon provider={props.provider} size={props.size} />
      <span>{props.children}</span>
    </span>
  );
}
