/*
 * Settings files the server cannot read. It keeps the last settings that
 * worked and says which file is broken: in its info, for a window that opens
 * meanwhile, and in an event the moment a save breaks one.
 */
import type { ConfigError } from "@haarness/sdk";

/** The files a `configuration.reload_failed` event names. A server from
 * before it named them sends one sentence. */
export function reloadFailure(payload: unknown): ConfigError[] {
  const { errors, error } = (payload ?? {}) as { errors?: unknown; error?: unknown };
  const named = Array.isArray(errors)
    ? errors.filter((item): item is ConfigError => typeof (item as ConfigError | null)?.message === "string")
    : [];
  if (named.length) return named;
  return [{ message: typeof error === "string" ? error : "" }];
}

/** What tells one set of errors from another: one put away stays away until
 * something else is wrong. */
export const errorsKey = (errors: ConfigError[]) =>
  errors.map((error) => `${error.path ?? ""}\n${error.message}`).join("\n\n");

/** The file's own name, as people call it. */
export const settingsFileName = (path: string) => path.split(/[/\\]/).pop() || path;
