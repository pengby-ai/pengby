/**
 * Pengby's environment variables, `PENGBY_*`. Each had a `HAARNESS_*` name,
 * which still works: `setting` reads both, as the CLI does
 * (`crates/haarness-protocol/src/brand.rs`).
 */
type Environment = Record<string, string | undefined>;
export type SettingName = `PENGBY_${string}`;

export const formerName = (name: SettingName) => "HAARNESS_" + name.slice("PENGBY_".length);

/**
 * A variable's value: its own, or its former name's when it is unset or empty.
 * Empty, not undefined, where a name is set to nothing and neither says more.
 */
export function setting(name: SettingName, env: Environment = process.env): string | undefined {
  const current = env[name];
  const former = env[formerName(name)];
  return current || former || (current ?? former);
}

/** `value` under both names, for a program that may know only the former. */
export function settingPair(name: SettingName, value: string): Record<string, string> {
  return { [name]: value, [formerName(name)]: value };
}

/** Whether a variable is one of Pengby's, under either name. */
export const ownSetting = (name: string) => /^(?:PENGBY|HAARNESS)_/.test(name);
