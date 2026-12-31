/** Production's addresses, the one in use first: one Cloud answers at both, and
 * what was saved before it moved names the former. */
export const PRODUCTION = ["https://pengby.com", "https://haarness.ai"];

const bare = (address: string) => address.replace(/\/+$/, "");
const isProduction = (address: string) => PRODUCTION.includes(bare(address));

/** Whether two addresses are one Cloud, with or without a trailing slash. */
export const sameCloud = (one: string, other: string) =>
  bare(one) === bare(other) || (isProduction(one) && isProduction(other));

/** The address a Cloud is known by in saved IDs: for production the one in
 * use, as the account bridge writes it; any other Cloud's stays as it is. */
export const knownCloud = (address: string) =>
  isProduction(address) ? PRODUCTION[0] + "/" : address;
