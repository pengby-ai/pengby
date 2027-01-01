/**
 * Pengby's phone apps: where each one is, or that it is still to come.
 * Settings (Remote access and About) shows both as they stand here, so the
 * day the Android app is out its `url` is all there is to fill in.
 */
export interface MobileApp {
  /** The system and its store, by the names they have in every language. */
  platform: string;
  store: string;
  /** Its page in the store; null until it is out. */
  url: string | null;
}

export const MOBILE_APPS: { ios: MobileApp & { url: string }; android: MobileApp } = {
  ios: { platform: "iPhone", store: "App Store", url: "https://apps.apple.com/app/pengby/id6824975500" },
  android: { platform: "Android", store: "Google Play", url: null },
};

/** Opens an app's store page in the system's browser; one still to come has none. */
export async function openStore(app: MobileApp) {
  if (app.url) await window.haarness.openExternal(app.url);
}

/**
 * The iPhone app's `url` as a QR code (version 3, level L): rows of `1`
 * (dark) and `0` (light) modules, without the quiet zone, as `qrPath` draws
 * them. The address changes about never, so the code is kept rather than
 * computed; tests/mobile-apps.test.ts reads it back and fails when the two
 * say different things.
 */
export const IOS_APP_QR = [
  "11111110001010110111001111111",
  "10000010101000010100101000001",
  "10111010000010011000101011101",
  "10111010111011010101001011101",
  "10111010010001001011101011101",
  "10000010110111011010101000001",
  "11111110101010101010101111111",
  "00000000011101010001100000000",
  "11111011110101000101010101010",
  "01001001101011001001111010001",
  "01100010001001011010101100000",
  "11100000000010001011011011010",
  "00010111011011100100000101100",
  "00011000100001100001111110001",
  "01000010101110111010010011100",
  "01100100110100010011100010010",
  "10110111011101101111000101100",
  "10101000011010001111001110101",
  "10101110001001010100110010100",
  "10101000101010000000110010010",
  "10011110100011110100111110111",
  "00000000111000001000100011111",
  "11111110110110011011101011100",
  "10000010011100001011100010010",
  "10111010100100010100111110100",
  "10111010101011001010000101111",
  "10111010110001110001101111110",
  "10000010110011001000110111010",
  "11111110111010100101010010100",
];
