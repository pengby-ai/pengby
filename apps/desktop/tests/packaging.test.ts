import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const root = new URL("..", import.meta.url);
const manifest = JSON.parse(readFileSync(new URL("package.json", root), "utf8"));
const entitlements = readFileSync(
  new URL(manifest.build.mac.entitlements, root),
  "utf8",
);

// Commands the agent or the terminal runs are children of Pengby, so macOS
// asks on Pengby's behalf. Without a usage string (and, under the hardened
// runtime, the matching entitlement) the request is refused without a prompt,
// and the app never appears in Privacy & Security.
test("commands run from the app can ask for calendars, reminders, camera and app automation", () => {
  const info = manifest.build.mac.extendInfo as Record<string, string>;
  for (const key of [
    "NSCalendarsUsageDescription",
    "NSCalendarsFullAccessUsageDescription",
    "NSRemindersUsageDescription",
    "NSRemindersFullAccessUsageDescription",
    "NSCameraUsageDescription",
    "NSAppleEventsUsageDescription",
    "NSMicrophoneUsageDescription",
    "NSSpeechRecognitionUsageDescription",
  ])
    assert.match(info[key] ?? "", /^Pengby .+\.$/, key);
  for (const key of [
    "com.apple.security.personal-information.calendars",
    "com.apple.security.device.camera",
    "com.apple.security.automation.apple-events",
    "com.apple.security.device.audio-input",
  ])
    assert.match(entitlements, new RegExp(`<key>${key.replaceAll(".", "\\.")}</key><true/>`), key);
  assert.equal(manifest.build.mac.entitlementsInherit, manifest.build.mac.entitlements);
  assert.equal(manifest.build.mac.hardenedRuntime, true);
});

// What the window loads is bundled by Vite into out/renderer. Listed as a
// runtime dependency as well, a package would carry all of it a second time.
test("the package carries only what the main process loads at run time", () => {
  assert.deepEqual(Object.keys(manifest.dependencies).sort(), [
    "@haarness/sdk",
    "devtools-protocol",
    "effect",
    "lighthouse",
    "puppeteer-core",
    "ws",
    "zod",
  ]);
  for (const name of ["solid-js", "marked", "dompurify", "@xterm/xterm", "@xterm/addon-search", "@codemirror/view"])
    assert.ok(manifest.devDependencies[name], name);
  assert.ok(manifest.build.files.includes("!out/**/*.map"));
});

// Chromium's own words (dialogs, spelling, media controls) in the languages
// Pengby speaks, and no others. macOS names them pt_BR, the rest pt-BR.
test("the package keeps Chromium's text in every language Pengby has, and no other", () => {
  const kept = new Set<string>(manifest.build.electronLanguages);
  const languages = JSON.parse(readFileSync(new URL("../../locales/languages.json", root), "utf8")) as { code: string }[];
  const wanted = new Set(["en-US"]);
  for (const { code } of languages) wanted.add(code).add(code.replace("-", "_"));
  assert.deepEqual([...kept].sort(), [...wanted].sort());
});

// Windows shows a notification under the name of the shortcut with the id the
// app gives itself; any other id is shown as it is.
test("Desktop gives itself the id its installer gives the Pengby shortcut", () => {
  const { build } = JSON.parse(readFileSync(new URL("package.json", root), "utf8"));
  const source = readFileSync(new URL("src/main/app-data.ts", root), "utf8");
  assert.equal(source.match(/APP_ID = "([^"]+)"/)?.[1], build.appId);
  assert.match(source, /setAppUserModelId\(APP_ID\)/);
  assert.equal(build.productName, "Pengby");
  assert.equal(source.match(/\bAPP_NAME = "([^"]+)"/)?.[1], "Pengby");
});
