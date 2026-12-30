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
