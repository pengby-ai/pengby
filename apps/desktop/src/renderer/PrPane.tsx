import type { PullRequest, PullRequestFile, PullRequestsUnavailable } from "@haarness/sdk";
import { createSignal, For, onMount, Show, type JSX } from "solid-js";
import { now } from "./clock";
import { fillDraft } from "./draft-fill";
import { errorLine, formatNumber, language, t } from "./i18n";
import { checkMark, hasFeedback, pullBadge, pullPrompt, pullState } from "./pull-request";
import { relativeAge } from "./relative-age";
import { useApp } from "./state";
import { Button, Icon } from "./ui";
import type { Vcs } from "./vcs";
import "./pull-request.css";

/** Rows shown before the rest are asked for. */
const CHECKS = 8;
const FILES = 8;
const FEEDBACK = 4;

/** The branch's pull request in the title bar: only when there is one. */
export function PrBadge(props: { vcs: Vcs; open: boolean; toggle: () => void }) {
  const badge = () => pullBadge(props.vcs.pull());
  return (
    <Show when={badge()}>
      {(mark) => (
        <button
          type="button"
          class={"pull-badge " + mark().tone}
          aria-label={t("Pull request {number}: {state}", { number: mark().text.split(" ")[0], state: t(mark().says) })}
          aria-pressed={props.open}
          title={props.vcs.pull()?.pullRequest?.title}
          onClick={props.toggle}
        >
          <span dir="ltr">
            {mark().text.split(" ")[0]}
            <Show when={mark().text.split(" ")[1]}>{(sign) => <i aria-hidden="true">{sign()}</i>}</Show>
          </span>
        </button>
      )}
    </Show>
  );
}

const reasons: Record<PullRequestsUnavailable, { title: string; detail: string; link?: { text: string; url: string } }> = {
  gh_missing: {
    title: "Install GitHub CLI (gh) to view pull requests",
    detail: "Pengby reads pull requests with it. Sign in once with gh auth login, then refresh.",
    link: { text: "Get GitHub CLI", url: "https://cli.github.com" },
  },
  signed_out: { title: "Sign in to GitHub CLI", detail: "Run gh auth login in a terminal, then refresh." },
  not_github: { title: "Not a GitHub repository", detail: "Pull requests show here for projects with a GitHub remote." },
  no_repository: { title: "Not a Git repository", detail: "Pull requests show here for projects with a GitHub remote." },
  untrusted: { title: "Trust this project first", detail: "Reading its pull requests runs programs its Git settings can name." },
  failed: { title: "GitHub did not answer", detail: "Check your connection, then refresh." },
};

/** The branch's pull request in the side panel. */
export function PrPane(props: { vcs: Vcs }) {
  const [problem, setProblem] = createSignal("");
  const answer = () => props.vcs.pull();
  const read = async (refresh: boolean) => {
    setProblem("");
    try {
      await props.vcs.readPull(refresh);
    } catch (error) {
      setProblem(errorLine(error));
    }
  };
  onMount(() => void read(false));
  return (
    <section class="pull-pane" aria-label={t("Pull request")}>
      <Show when={answer()?.pullRequest} fallback={<Nothing vcs={props.vcs} problem={problem()} read={() => void read(true)} />}>
        {(pull) => <Detail pull={pull()} reading={props.vcs.reading()} problem={problem()} read={() => void read(true)} />}
      </Show>
    </section>
  );
}

function Nothing(props: { vcs: Vcs; problem: string; read: () => void }) {
  const answer = () => props.vcs.pull();
  const why = () => {
    const reason = answer()?.unavailable;
    return reason ? reasons[reason] : undefined;
  };
  const title = () => {
    const reason = why();
    return reason ? t(reason.title) : t("No pull request yet");
  };
  const said = () => {
    if (props.problem) return props.problem;
    const reason = why();
    if (reason) return t(reason.detail);
    const branch = answer()?.branch;
    return branch
      ? t("Nothing is open for {branch}. Push it and open one, and it shows here.", { branch })
      : t("A commit is checked out by itself. Switch to a branch to see its pull request.");
  };
  return (
    <div class="pull-empty" role="status">
      <Show when={answer() || props.problem} fallback={<span class="spinner" aria-label={t("Loading…")} />}>
        <Icon name="pull" size="xl" />
        <h2>{props.problem ? t("Couldn’t read the pull request") : title()}</h2>
        <p>{said()}</p>
        <Show when={answer()?.unavailable === "failed" && answer()?.message}>
          <pre>{answer()?.message}</pre>
        </Show>
        <div class="pull-empty-actions">
          <Show when={why()?.link}>
            {(link) => (
              <button type="button" onClick={() => void window.haarness.openExternal(link().url)}>
                {t(link().text)}
                <Icon name="external" size="xs" />
              </button>
            )}
          </Show>
          <button type="button" disabled={props.vcs.reading()} onClick={props.read}>{t("Refresh")}</button>
        </div>
      </Show>
    </div>
  );
}

function Detail(props: { pull: PullRequest; reading: boolean; problem: string; read: () => void }) {
  const app = useApp();
  const pull = () => props.pull;
  const state = () => pullState(pull().state);
  const counts = () => {
    const { passing, failing, pending } = pull().checkCounts;
    return [
      failing ? t("{count} failed", { count: formatNumber(failing) }) : "",
      pending ? t("{count} running", { count: formatNumber(pending) }) : "",
      passing ? t("{count} passed", { count: formatNumber(passing) }) : "",
    ]
      .filter(Boolean)
      .join(" · ");
  };
  const review = () =>
    pull().reviewDecision === "approved"
      ? { text: t("Approved"), tone: "good" }
      : pull().reviewDecision === "changes_requested"
        ? { text: t("Changes requested"), tone: "bad" }
        : pull().reviewDecision === "review_required"
          ? { text: t("Review needed"), tone: "pending" }
          : undefined;
  const open = (url: string) => void app.run(() => window.haarness.openExternal(url));
  return (
    <>
      <header class="pull-head">
        <div class="pull-line">
          <span class={"pull-state " + state().tone}>{t(state().text)}</span>
          <span class="pull-number" dir="ltr">#{pull().number}</span>
          <button type="button" class="pull-quiet" onClick={() => open(pull().url)}>
            {t("Open on GitHub")}
            <Icon name="external" size="xs" />
          </button>
          <Button
            icon="refresh"
            size="sm"
            class={props.reading ? "pull-reading" : undefined}
            label={t("Refresh")}
            disabled={props.reading}
            onClick={props.read}
          />
        </div>
        <h2 dir="auto">{pull().title}</h2>
        <p class="pull-from">
          <Show when={pull().author}><bdi>{pull().author}</bdi></Show>
          <span class="pull-branches" dir="ltr">
            {pull().branch} <span aria-hidden="true">→</span> {pull().base}
          </span>
        </p>
        <div class="pull-actions">
          <button
            type="button"
            class={hasFeedback(pull()) ? "primary" : undefined}
            onClick={() => void app.run(() => fillDraft(app, pullPrompt(pull(), "feedback")))}
          >
            {t("Ask agent to address PR feedback")}
          </button>
          <button
            type="button"
            class={hasFeedback(pull()) ? undefined : "primary"}
            onClick={() => void app.run(() => fillDraft(app, pullPrompt(pull(), "review")))}
          >
            {t("Review this PR")}
          </button>
        </div>
        <Show when={props.problem}>
          <p class="error" role="alert">{props.problem}</p>
        </Show>
      </header>
      <Section title={t("Checks")} note={counts()}>
        <Limited items={pull().checkRuns} limit={CHECKS} empty={t("No checks run on this branch.")}>
          {(check) => {
            const mark = () => checkMark(check.status);
            const inside = () => (
              <>
                <Icon name={mark().icon} size="sm" class={"pull-mark " + mark().tone} />
                <span class="pull-name">{check.name}</span>
                <Show when={check.workflow && check.workflow !== check.name}><small>{check.workflow}</small></Show>
                <span class="sr-only">{t(mark().says)}</span>
              </>
            );
            return (
              <Show when={check.url} fallback={<div class="pull-row">{inside()}</div>}>
                {(url) => <button type="button" class="pull-row" onClick={() => open(url())}>{inside()}</button>}
              </Show>
            );
          }}
        </Limited>
      </Section>
      <Section title={t("Review")} note={review()?.text} tone={review()?.tone}>
        <Show when={pull().reviewers.length}>
          <div class="pull-reviewers">
            <For each={pull().reviewers}>
              {(reviewer) => (
                <span class="pull-reviewer">
                  <Icon
                    name={reviewer.review === "approved" ? "check" : reviewer.review === "changes_requested" ? "edit" : "chat"}
                    size="xs"
                    class={reviewer.review === "approved" ? "good" : reviewer.review === "changes_requested" ? "bad" : ""}
                  />
                  <bdi>{reviewer.author}</bdi>
                </span>
              )}
            </For>
          </div>
        </Show>
        <Limited items={pull().feedback} limit={FEEDBACK} empty={pull().reviewers.length ? "" : t("Nobody has reviewed it yet.")}>
          {(item) => (
            <div class="pull-feedback">
              <p class="pull-from">
                <bdi>{item.author}</bdi>
                <Show when={item.createdAt}>
                  {(at) => <time>{relativeAge(at(), now(), language(), t("now"))}</time>}
                </Show>
              </p>
              <p class="pull-words" dir="auto">{item.text}</p>
            </div>
          )}
        </Limited>
      </Section>
      <Section
        title={t("Files")}
        note={formatNumber(pull().changedFiles)}
        extra={<Lines additions={pull().additions} deletions={pull().deletions} />}
      >
        <Limited items={pull().files} limit={FILES} empty={t("No files changed.")}>
          {(file) => <FileRow file={file} />}
        </Limited>
        <Show when={pull().changedFiles > pull().files.length}>
          <p class="pull-note">
            {t("{count} more on GitHub", { count: formatNumber(pull().changedFiles - pull().files.length) })}
          </p>
        </Show>
      </Section>
    </>
  );
}

function FileRow(props: { file: PullRequestFile }) {
  const at = () => props.file.path.lastIndexOf("/");
  return (
    <div class="pull-row" title={props.file.path}>
      <Icon name="file" size="sm" class="pull-mark" />
      <span class="pull-name" dir="ltr">{props.file.path.slice(at() + 1)}</span>
      <small><bdi dir="ltr">{props.file.path.slice(0, Math.max(0, at()))}</bdi></small>
      <Lines additions={props.file.additions} deletions={props.file.deletions} />
    </div>
  );
}

const Lines = (props: { additions: number; deletions: number }) => (
  <span class="pull-lines">
    <bdi dir="ltr" class="tool-stat-add">+{formatNumber(props.additions)}</bdi>
    <bdi dir="ltr" class="tool-stat-remove">−{formatNumber(props.deletions)}</bdi>
  </span>
);

function Section(props: { title: string; note?: string; tone?: string; extra?: JSX.Element; children: JSX.Element }) {
  return (
    <section class="pull-section" aria-label={props.title}>
      <div class="pull-heading">
        <h3>{props.title}</h3>
        <span class={props.tone}>{props.note}</span>
        {props.extra}
      </div>
      {props.children}
    </section>
  );
}

/** The first rows of a list, and the rest once asked for. */
function Limited<T>(props: { items: T[]; limit: number; empty: string; children: (item: T) => JSX.Element }) {
  const [every, setEvery] = createSignal(false);
  // One row more than the limit is shown rather than counted.
  const shown = () => (every() || props.items.length <= props.limit + 1 ? props.items : props.items.slice(0, props.limit));
  return (
    <Show when={props.items.length} fallback={<Show when={props.empty}><p class="pull-note">{props.empty}</p></Show>}>
      <div class="pull-rows">
        <For each={shown()}>{props.children}</For>
      </div>
      <Show when={shown().length < props.items.length}>
        <button type="button" class="pull-more" onClick={() => setEvery(true)}>
          {t("And {count} more", { count: formatNumber(props.items.length - shown().length) })}
        </button>
      </Show>
    </Show>
  );
}
