/** Where Pengby looks for each engine it knows, pointed at nothing. A person
 * who runs the tests has engines of their own, signed in, and those come on by
 * themselves: they would show in the new chat, the model picker and the @ list
 * of every spec, and could be started on that person's account. A spec that
 * wants an engine names a stand-in over the one it needs (engines.spec.ts). */
export const NO_ENGINES: Record<string, string> = Object.fromEntries(
  [
    "CLAUDE_CODE", "CODEX", "ANTIGRAVITY", "OPENCODE", "COPILOT", "CURSOR", "GEMINI_CLI",
    "KIRO", "PI", "MUSE", "FX", "HERMES", "GROK",
  ].map((name) => [`PENGBY_${name}_PATH`, "/nonexistent/pengby-test-engine"]),
);

/** Pengby Model Runner as if it were neither here nor running: the models of a
 * person's own would show in every spec's picker. The spec that wants one names
 * a stand-in over it (local-models.spec.ts). */
export const NO_RUNNER: Record<string, string> = {
  PENGBY_RUNNER_URL: "http://127.0.0.1:9",
  PENGBY_RUNNER_BIN: "/nonexistent/pengby-test-runner",
};
