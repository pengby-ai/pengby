import { createSignal } from "solid-js";
import type { SshStatus } from "../ssh";
import { t } from "./i18n";

const [states, setStates] = createSignal<SshStatus[]>([]);
let following: (() => void) | undefined;

/** How the connection to `target` goes, as the main process last said. */
export function sshStatus(target: string): SshStatus {
  if (!following) {
    following = window.haarness.onEvent((event) => {
      if (event.kind === "ssh") setStates(event.data as SshStatus[]);
    });
    void window.haarness.sshStates().then(setStates).catch(() => {});
  }
  return states().find((item) => item.target === target) ?? { target, state: "disconnected" };
}

/** The pill's words. One that failed is as disconnected as one never opened;
 * the line under it says why. */
export const sshLabel = (status: SshStatus) =>
  t(
    status.state === "connected"
      ? "Connected"
      : status.state === "connecting"
        ? "Connecting"
        : status.state === "reconnecting"
          ? "Reconnecting"
          : "Disconnected",
  );

/** What is going on while the first connection is made. */
export const sshProgress = (status: SshStatus) =>
  status.step === "install"
    ? t("Installing Pengby on {computer}…", { computer: status.target })
    : status.step === "start" || status.step === "tunnel"
      ? t("Opening the folder…")
      : t("Signing in on {computer}…", { computer: status.target });

/** Why there is no connection, and what to do about it. */
export function sshProblem(status: SshStatus) {
  const computer = status.target;
  switch (status.code) {
    case "not-installed":
      return t("{computer} doesn’t have Pengby yet.", { computer });
    case "unreachable":
      return t("{computer} doesn’t answer. Check its name, and that it is switched on.", { computer });
    case "auth":
      return t("{computer} didn’t accept your SSH key. Run ssh {computer} in a terminal to see what it asks for.", { computer });
    case "host-key":
      return t("{computer} is new here, or its host key changed. Run ssh {computer} in a terminal to check it.", { computer });
    case "no-folder":
      return t("{computer} has no such folder.", { computer });
    case "invalid-target":
      return t("Enter a host from your SSH config, or user@host.");
    case "no-ssh":
      return t("This computer has no ssh command. Install OpenSSH, then try again.");
    default:
      return status.message ?? "";
  }
}
