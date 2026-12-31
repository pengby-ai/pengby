/** Bundles the extension and its view into `dist/`. The SDK's client is taken in from its source. */
import { rm } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = fileURLToPath(new URL("..", import.meta.url));
await rm(new URL("../dist", import.meta.url), { recursive: true, force: true });
const shared = { absWorkingDir: root, bundle: true, minify: true, legalComments: "none", logLevel: "warning" };
await Promise.all([
  build({
    ...shared,
    entryPoints: ["src/extension.ts"],
    outfile: "dist/extension.js",
    platform: "node",
    format: "cjs",
    // The Node of the oldest editor in package.json's engines.
    target: "node20",
    external: ["vscode"],
  }),
  build({
    ...shared,
    entryPoints: { webview: "src/webview/main.ts" },
    outdir: "dist",
    platform: "browser",
    format: "iife",
    target: "chrome122",
  }),
  build({ ...shared, entryPoints: { webview: "src/webview/style.css" }, outdir: "dist" }),
]);
