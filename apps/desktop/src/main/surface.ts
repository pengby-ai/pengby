/** The header that says which part of Pengby a request comes from, so the
 * turns it starts count under it (docs/USAGE-STATISTICS.md). */
export const SURFACE_HEADER = "X-Pengby-Surface";

/** `send` for a client of a Pengby server: every request says it comes from
 * Desktop, beside the headers it has already. */
export function surfaceFetch(send?: typeof fetch): typeof fetch {
  return (input, init) => {
    // As `fetch` reads them: `init`'s headers stand in for the request's own.
    const headers = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
    headers.set(SURFACE_HEADER, "desktop");
    return (send ?? fetch)(input, { ...init, headers });
  };
}
