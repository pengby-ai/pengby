import { createSignal } from "solid-js";
import type { ExternalApp } from "../shared";
import { t } from "./i18n";
import type { MenuAction } from "./MenuButton";

/** The editors and terminals of this computer, read again as a menu that
 * lists them opens: one installed since then is there the next time. */
const [apps, setApps] = createSignal<ExternalApp[]>([]);
export function readExternalApps() {
  void window.haarness
    .externalApps()
    .then((next) => {
      if (next.length !== apps().length || next.some((app, index) => app.id !== apps()[index].id)) setApps(next);
    })
    .catch(() => {});
}

/** The "Open in…" item for a folder or a file of a project on this
 * computer: its editors, its terminals, then the file manager. */
export function openInItem(options: {
  connection: string;
  path?: string;
  run: (task: () => Promise<unknown>) => void;
  reveal: { label: string; run: () => void };
  disabled?: boolean;
}): MenuAction {
  const open = (app: ExternalApp) => () =>
    options.run(() => window.haarness.openIn(app.id, options.connection, options.path));
  const named = (kind: ExternalApp["kind"]) => apps().filter((app) => app.kind === kind);
  const groups = [named("editor"), named("terminal")].filter((group) => group.length);
  return {
    label: t("Open in…"),
    icon: "external",
    disabled: options.disabled,
    submenu: [
      ...groups.flatMap((group, at) =>
        group.map((app, index) => ({ label: app.name, divider: at > 0 && index === 0, run: open(app) })),
      ),
      { label: options.reveal.label, divider: groups.length > 0, run: options.reveal.run },
    ],
  };
}
