/** An environment variable of Pengby's, `PENGBY_*`, or the `HAARNESS_*` it was where that one is unset. */
export function setting(name: `PENGBY_${string}`): string | undefined {
  const current = process.env[name];
  const former = process.env["HAARNESS_" + name.slice("PENGBY_".length)];
  return current || former || (current ?? former);
}
