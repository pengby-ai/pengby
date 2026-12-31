import { For, Show, createSignal } from "solid-js";
import { t } from "./i18n";
import { useApp } from "./state";
import { Icon } from "./ui";
import { Markdown } from "./Markdown";
import { linkTarget } from "./link-target";
import { isOpen, setOpen } from "./disclosure";
import type { CheckStatus, CompletionReport, ReportFile } from "./presentation";
import "./presentation.css";

/** Files named before the rest are counted. */
const FILE_LIMIT = 6;
const checkIcon = { passed: "check", failed: "close", skipped: "minus" } as const;

/**
 * What an agent finished, at a glance: the outcome, what it checked and the
 * files it touched. The longer account stays folded, and what to do next is a
 * message to take into the box, never one sent by itself.
 */
export function CompletionReportCard(props: {
  id: string;
  report: CompletionReport;
  /** Takes a next step into the message box. Absent once the chat has moved
   * on, when the steps no longer show. */
  suggest?: (text: string) => void;
}) {
  const app = useApp();
  const details = () => `report:${props.id}`;
  const failing = () => props.report.checks.some((check) => check.status === "failed");
  const [everyFile, setEveryFile] = createSignal(false);
  // One file more than the limit is shown rather than counted.
  const files = () =>
    everyFile() || props.report.files.length <= FILE_LIMIT + 1
      ? props.report.files
      : props.report.files.slice(0, FILE_LIMIT);
  const hidden = () => props.report.files.length - files().length;
  const status = (value: CheckStatus) =>
    value === "passed" ? t("Passed") : value === "failed" ? t("Failed") : t("Skipped");
  /** The project's (or the chat's own) folder, which a file has to be in. */
  const folder = () => {
    const connection = app.state.connection;
    return (connection?.chatHome ? app.chatFolder() : connection?.workspace) ?? "";
  };
  const place = (path: string) => {
    if (!folder()) return undefined;
    // A path is not an address: what an address would take for a fragment, a
    // query or an escape is part of the file's name here.
    const target = linkTarget(path.replace(/[%#?]/g, encodeURIComponent), { root: folder() });
    return target.kind === "file" && target.path ? target : undefined;
  };
  const open = (path: string) => {
    const connection = app.state.connection;
    const target = place(path);
    if (!connection || !target) return;
    app.set("fileRequest", {
      connection: connection.id,
      path: target.path,
      sequence: Date.now(),
      thread: app.state.selected || undefined,
      link: true,
      ...(target.line ? { line: target.line } : {}),
    });
  };
  const Chip = (chip: { file: ReportFile }) => {
    const shown = () => place(chip.file.path)?.path ?? chip.file.path;
    const name = () => shown().split(/[\\/]/).at(-1) || shown();
    const inside = () => (
      <>
        <Icon name="file" size="xs" />
        <bdi class="report-file-name">{name()}</bdi>
        <Show when={chip.file.additions}>
          <span class="tool-stat-add" dir="ltr">+{chip.file.additions}</span>
        </Show>
        <Show when={chip.file.deletions}>
          <span class="tool-stat-remove" dir="ltr">−{chip.file.deletions}</span>
        </Show>
      </>
    );
    return (
      <Show
        when={place(chip.file.path)}
        fallback={
          <span class="report-file" title={shown()}>
            {inside()}
          </span>
        }
      >
        <button
          type="button"
          class="report-file"
          title={shown()}
          aria-label={t("Open {name}", { name: shown() })}
          onClick={() => open(chip.file.path)}
        >
          {inside()}
        </button>
      </Show>
    );
  };
  return (
    <section class="report-card" data-failing={failing() || undefined} aria-label={props.report.title}>
      <header>
        <span class="report-badge" aria-hidden="true">
          <Icon name={failing() ? "alert" : "check"} size="sm" />
        </span>
        <div>
          <h3 dir="auto">{props.report.title}</h3>
          <p dir="auto">{props.report.summary}</p>
        </div>
      </header>
      <Show when={props.report.checks.length}>
        <ul class="report-row" aria-label={t("Checks")}>
          <For each={props.report.checks}>
            {(check) => (
              <li
                class="report-check"
                data-status={check.status}
                title={[check.label, check.detail].filter(Boolean).join(" — ")}
              >
                <Icon name={checkIcon[check.status]} size="xs" />
                <span class="sr-only">{status(check.status)}: </span>
                {/* The two read on from each other in their own language's
                    direction, whichever way the card runs. */}
                <span class="report-check-words" dir="auto">
                  <span>{check.label}</span>
                  {/* Why something failed or was left out is worth a glance;
                      what a passed check did is on hover. */}
                  <Show when={check.status !== "passed" && check.detail}>
                    <span class="report-check-detail">{check.detail}</span>
                  </Show>
                </span>
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={props.report.files.length}>
        <ul class="report-row" aria-label={t("Files")}>
          <For each={files()}>
            {(file) => (
              <li>
                <Chip file={file} />
              </li>
            )}
          </For>
          <Show when={hidden() > 0}>
            <li>
              <button type="button" class="report-file report-more" onClick={() => setEveryFile(true)}>
                {t("+{count} more", { count: hidden() })}
              </button>
            </li>
          </Show>
        </ul>
      </Show>
      <Show when={props.report.body}>
        {(body) => (
          <details
            class="report-details"
            open={isOpen(details())}
            onToggle={(event) => setOpen(details(), event.currentTarget.open)}
          >
            <summary>
              <Icon name="chevron" size="xs" />
              {t("Details")}
            </summary>
            <Show when={isOpen(details())}>
              <Markdown text={body()} />
            </Show>
          </details>
        )}
      </Show>
      <Show when={props.suggest && props.report.nextSteps.length}>
        <ul class="report-row report-next" aria-label={t("What to do next")}>
          <For each={props.report.nextSteps}>
            {(step) => (
              <li>
                <button type="button" title={step} onClick={() => props.suggest?.(step)}>
                  <span dir="auto">{step}</span>
                  <Icon name="forward" size="xs" />
                </button>
              </li>
            )}
          </For>
        </ul>
      </Show>
    </section>
  );
}
