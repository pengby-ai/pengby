import { createSignal, createUniqueId, For, onCleanup, onMount, Show } from "solid-js";
import { matchingHosts, sshPlace, sshTarget, type SshHost } from "../ssh";
import { cancelled } from "./error-text";
import { errorLine, t } from "./i18n";
import { sshProblem, sshProgress, sshStatus } from "./ssh-state";
import { useApp } from "./state";
import { Button, Icon } from "./ui";

/**
 * A computer to reach over SSH: a host of ~/.ssh/config or user@host, a
 * folder there and a name, the last two optional. Pengby is put on a computer
 * that has none only when the person says so.
 */
export function SshForm(props: { close: () => void }) {
  const app = useApp();
  const id = createUniqueId();
  const [typed, setTyped] = createSignal("");
  const [folder, setFolder] = createSignal("");
  const [name, setName] = createSignal("");
  const [hosts, setHosts] = createSignal<SshHost[]>([]);
  const [listed, setListed] = createSignal(false);
  const [active, setActive] = createSignal(-1);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal("");
  /** The computer the last attempt was for: its status has the details. */
  const [tried, setTried] = createSignal("");
  const [copied, setCopied] = createSignal(false);
  let field!: HTMLInputElement;
  let gone = false;
  const matches = () => (listed() && !busy() ? matchingHosts(hosts(), typed()) : []);
  const status = () => sshStatus(tried());
  const install = () => (error() && status().code === "not-installed" ? status().install : undefined);

  onMount(() => {
    field.focus();
    void window.haarness.sshHosts().then(setHosts).catch(() => {});
  });
  // Closed on the way: what was only being tried does not go on.
  onCleanup(() => {
    gone = true;
    if (busy()) giveUp();
  });
  const saved = (target: string) => app.state.servers.some((item) => item.ssh === target);
  function giveUp() {
    if (tried() && !saved(tried())) void window.haarness.sshDisconnect(tried()).catch(() => {});
  }
  function choose(host: SshHost) {
    setTyped(host.alias);
    setListed(false);
    setActive(-1);
    setError("");
    field.focus();
  }
  async function connect(withInstall = false) {
    if (busy()) return;
    const target = sshTarget(typed());
    setListed(false);
    if (!target) {
      setTried("");
      setError(t("Enter a host from your SSH config, or user@host."));
      field.focus();
      return;
    }
    setTried(target);
    setError("");
    setBusy(true);
    try {
      const connected = await app.connect(
        {
          ssh: target,
          ...(folder().trim() ? { workspace: folder().trim() } : {}),
          ...(name().trim() ? { label: name().trim() } : {}),
          ...(withInstall ? { install: true } : {}),
        },
        false,
        true,
      );
      if (gone) return;
      if (connected) props.close();
    } catch (failure) {
      if (!gone && !cancelled(failure)) setError(sshProblem(status()) || errorLine(failure));
    } finally {
      setBusy(false);
    }
  }
  return (
    <form
      class="ssh-form"
      aria-busy={busy()}
      onSubmit={(event) => {
        event.preventDefault();
        void connect(!!install());
      }}
    >
      <p class="muted">{t("Work in a folder of a computer you can sign in to with ssh. Nothing is opened to the network there.")}</p>
      <fieldset disabled={busy()}>
        <label class="field ssh-host">
          <span>{t("Computer")}</span>
          <input
            ref={field}
            role="combobox"
            aria-label={t("Computer")}
            aria-autocomplete="list"
            aria-expanded={matches().length > 0}
            aria-controls={id + "-hosts"}
            aria-activedescendant={active() >= 0 && matches().length ? `${id}-host-${active()}` : undefined}
            placeholder={hosts()[0]?.alias ?? "user@host"}
            dir="ltr"
            required
            spellcheck={false}
            autocapitalize="off"
            autocomplete="off"
            value={typed()}
            onFocus={() => setListed(true)}
            onClick={() => setListed(true)}
            onBlur={() => setListed(false)}
            onInput={(event) => {
              setTyped(event.currentTarget.value);
              setListed(true);
              setActive(-1);
              setError("");
            }}
            onKeyDown={(event) => {
              const list = matches();
              if (!list.length) return;
              if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                event.preventDefault();
                const step = event.key === "ArrowDown" ? 1 : -1;
                setActive((index) => (index < 0 ? (step > 0 ? 0 : list.length - 1) : (index + step + list.length) % list.length));
              } else if ((event.key === "Enter" || event.key === "Tab") && active() >= 0) {
                event.preventDefault();
                choose(list[active()]);
              } else if (event.key === "Escape") {
                event.preventDefault();
                event.stopPropagation();
                setListed(false);
              }
            }}
          />
          <Show when={matches().length}>
            <ul id={id + "-hosts"} class="ssh-hosts" role="listbox" aria-label={t("Hosts in your SSH config")}>
              <For each={matches()}>
                {(host, index) => (
                  <li
                    id={`${id}-host-${index()}`}
                    role="option"
                    aria-selected={active() === index()}
                    onPointerDown={(event) => event.preventDefault()}
                    onPointerMove={() => setActive(index())}
                    onClick={(event) => {
                      event.preventDefault();
                      choose(host);
                    }}
                  >
                    <Icon name="server" size="sm" />
                    <span dir="ltr">{host.alias}</span>
                    <small dir="ltr">{sshPlace(host)}</small>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        </label>
        <label class="field">
          <span>
            {t("Folder")} <small>{t("optional")}</small>
          </span>
          <input
            aria-label={t("Folder")}
            placeholder={t("Your home folder")}
            dir={folder() ? "ltr" : undefined}
            spellcheck={false}
            autocomplete="off"
            value={folder()}
            onInput={(event) => setFolder(event.currentTarget.value)}
          />
        </label>
        <label class="field">
          <span>
            {t("Name")} <small>{t("optional")}</small>
          </span>
          <input
            aria-label={t("Name")}
            placeholder={typed().trim() || t("Shown in the server list")}
            value={name()}
            onInput={(event) => setName(event.currentTarget.value)}
          />
        </label>
      </fieldset>
      <Show when={error()}>
        <p class="server-connect-error" role="alert" title={status().message}>{error()}</p>
      </Show>
      <Show when={install()}>
        {(command) => (
          <div class="ssh-install">
            <p class="muted">{t("Install and connect runs this line there. You can also run it yourself.")}</p>
            <div>
              <code dir="ltr">{command()}</code>
              <Button
                icon={copied() ? "check" : "copy"}
                size="sm"
                label={copied() ? t("Copied") : t("Copy command")}
                onClick={() =>
                  void app.run(async () => {
                    await navigator.clipboard.writeText(command());
                    setCopied(true);
                    setTimeout(() => setCopied(false), 1800);
                  })
                }
              />
            </div>
          </div>
        )}
      </Show>
      <footer>
        <Show when={busy()}>
          <span class="ssh-progress" role="status">
            <span class="spinner" aria-hidden="true" />
            {sshProgress(status())}
          </span>
        </Show>
        <button
          type="button"
          onClick={() => {
            if (busy()) giveUp();
            props.close();
          }}
        >
          {t("Cancel")}
        </button>
        <button type="submit" class="primary" disabled={busy() || !typed().trim()}>
          {busy() ? t("Connecting…") : install() ? t("Install and connect") : t("Connect")}
        </button>
      </footer>
    </form>
  );
}
