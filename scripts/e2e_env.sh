# Sourced by the end-to-end shell scripts, which name Pengby's settings the former way (HAARNESS_BIN,
# HAARNESS_DATA_DIR). Pengby reads those where the new name is unset, so a setting the caller has under its new
# name (PENGBY_BIN, PENGBY_DATA_DIR) is moved to the former one: a script then takes it, or replaces it with the
# run's own, and never starts Pengby on the person's data beside its own setting.
for pengby_name in $(env | sed -n 's/^PENGBY_\([A-Za-z0-9_]*\)=.*/\1/p'); do
  eval "HAARNESS_$pengby_name=\$PENGBY_$pengby_name; export HAARNESS_$pengby_name"
  unset "PENGBY_$pengby_name"
done
unset pengby_name
# None of the person's own engines, which come on by themselves where they are signed in, joins a test's chats. Engines
# read no former name, so this comes after the move above.
for pengby_name in CLAUDE_CODE CODEX ANTIGRAVITY OPENCODE COPILOT CURSOR GEMINI_CLI KIRO PI MUSE FX HERMES GROK; do
  eval "export PENGBY_${pengby_name}_PATH=/nonexistent/pengby-test-engine"
done
unset pengby_name
