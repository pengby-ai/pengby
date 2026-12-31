import type { VcsBranchesResponse, VcsCheckoutRequest, VcsCheckoutResponse, VcsPullRequestResponse } from "@haarness/sdk";
import { createEffect, createSignal, on, onCleanup } from "solid-js";
import { BRANCHES } from "./branches";
import { PULL_REQUESTS } from "./pull-request";
import type { useApp } from "./state";

/** The remotes are asked in the background; this is how often to look. */
const FETCH_LOOK_MS = 1_000;
const FETCH_LOOKS = 125;
/** Checks under way are looked at again this often while the window shows. */
const CHECKS_MS = 30_000;
/** Coming back to the window reads again, but not on every glance. */
const RETURN_MS = 15_000;
/** A reading that failed is tried again after this. */
const AGAIN_MS = 500;

/**
 * The open project's branch and its pull request, for the title bar and the
 * panels under it. Read again when a chat has finished (its agent may have
 * switched, pushed or merged), when the person comes back to the window, and
 * while checks run.
 */
export function createVcs(app: ReturnType<typeof useApp>) {
  const { state } = app;
  const [branches, setBranches] = createSignal<VcsBranchesResponse>();
  const [pull, setPull] = createSignal<VcsPullRequestResponse>();
  const [reading, setReading] = createSignal(false);
  /** Counts the projects opened, so an answer for an earlier one is dropped. */
  let opened = 0;
  let last = 0;
  /** Readings of the branches begun, and the latest one shown. */
  let begun = 0;
  let shown = 0;

  const has = (capability: string) =>
    state.connectionStatus === "Connected" && !!state.connection?.info.capabilities.includes(capability);
  const offered = () => has(BRANCHES) && !state.connection?.chatHome;

  /** A connection made again cuts off what the old one was asked, as when a
   * worktree goes: a reading is asked once more before it counts as failed. */
  async function twice<T>(ask: () => Promise<T>) {
    const mine = opened;
    try {
      return await ask();
    } catch (error) {
      await new Promise((resolve) => setTimeout(resolve, AGAIN_MS));
      if (mine !== opened) throw error;
      return ask();
    }
  }
  /** Asks for the branches and shows them, unless a later reading already
   * did: a slow answer must not bring back a branch that has gone. */
  async function askBranches(fetch = false) {
    const mine = opened, turn = ++begun;
    const answer = await twice(() => app.api<VcsBranchesResponse>("vcsBranches", fetch ? { fetch: true } : {}));
    if (mine !== opened) return;
    if (turn > shown) {
      shown = turn;
      setBranches(answer);
    }
    return answer;
  }
  async function readBranches(fetch = false) {
    if (!offered()) return;
    const mine = opened;
    let answer = await askBranches(fetch);
    for (let look = 0; fetch && answer?.fetching && look < FETCH_LOOKS; look++) {
      await new Promise((resolve) => setTimeout(resolve, FETCH_LOOK_MS));
      if (mine !== opened) return;
      answer = await askBranches();
    }
  }
  async function readPull(refresh = false) {
    if (!has(PULL_REQUESTS) || state.connection?.chatHome) return;
    const mine = opened;
    setReading(true);
    try {
      const answer = await twice(() => app.api<VcsPullRequestResponse>("vcsPullRequest", refresh ? { refresh: true } : {}));
      if (mine === opened) setPull(answer);
    } finally {
      if (mine === opened) setReading(false);
    }
  }
  /** Both, quietly: a title bar has no room for why Git did not answer. */
  const read = () => {
    last = Date.now();
    void readBranches().catch(() => {});
    void readPull().catch(() => {});
  };

  createEffect(
    on(
      () => [state.connection?.id, offered(), state.catalogVersion] as const,
      ([id], before) => {
        if (id !== before?.[0]) {
          opened++;
          setBranches(undefined);
          setPull(undefined);
          setReading(false);
        }
        if (id && offered()) read();
      },
    ),
  );
  createEffect(
    on(
      () => state.turns.length,
      (running, before) => {
        if (before !== undefined && running < before) read();
      },
    ),
  );
  // The pull request of a branch switched to elsewhere is another one.
  createEffect(
    on(
      () => branches()?.current,
      (_, before) => {
        if (before !== undefined) void readPull().catch(() => {});
      },
      { defer: true },
    ),
  );
  createEffect(() => {
    if (pull()?.pullRequest?.checks !== "pending") return;
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") void readPull().catch(() => {});
    }, CHECKS_MS);
    onCleanup(() => clearInterval(timer));
  });
  const returned = () => {
    if (Date.now() - last > RETURN_MS) read();
  };
  window.addEventListener("focus", returned);
  onCleanup(() => window.removeEventListener("focus", returned));

  return {
    offered,
    branches,
    pull,
    /** The pull request is being read. */
    reading,
    readBranches,
    readPull,
    async checkout(request: VcsCheckoutRequest) {
      const answer = await app.api<VcsCheckoutResponse>("vcsCheckout", request);
      setPull(undefined);
      // Files, Review and the sidebar show the other branch's now.
      app.set("catalogVersion", (value) => value + 1);
      void app.refreshProjects().catch(() => {});
      if (answer.warning) app.notify(answer.warning);
      return answer;
    },
  };
}
export type Vcs = ReturnType<typeof createVcs>;
