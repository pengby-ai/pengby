import { defineConfig } from "electron-vite";
import solid from "vite-plugin-solid";
import { resolve } from "node:path";
import { withCloudImages } from "./src/image-policy";
export default defineConfig({
  main: {
    // An error in the log still says which function threw, though the bundle
    // is minified; the source map beside it, which no package carries, has
    // its lines.
    esbuild: { keepNames: true },
    // The browser driver is linked TypeScript source with its own node_modules;
    // its effect imports must resolve to Desktop's copy, as Desktop's own do.
    resolve: { dedupe: ["effect"] },
    build: {
      minify: "esbuild",
      sourcemap: "hidden",
      rollupOptions: {
        input: resolve("src/main/index.ts"),
        external: ["electron"],
      },
    },
  },
  preload: {
    esbuild: { keepNames: true },
    build: {
      minify: "esbuild",
      sourcemap: "hidden",
      rollupOptions: {
        // One file each: a sandboxed preload cannot load a shared chunk.
        input: {
          index: resolve("src/preload/index.ts"),
          "quick-entry": resolve("src/preload/quick-entry.ts"),
          tray: resolve("src/preload/tray.ts"),
        },
        output: { format: "cjs", entryFileNames: "[name].cjs" },
      },
    },
  },
  renderer: {
    root: "src/renderer",
    // The diagram worker loads each kind of diagram as it is needed.
    worker: { format: "es" },
    plugins: [
      solid(),
      {
        name: "formula-fonts",
        enforce: "pre",
        // Chromium reads woff2; the older copies of each face would only be carried along.
        transform: (code, id) =>
          /katex\.min\.css(?:$|\?)/.test(id)
            ? { code: code.replace(/,url\([^)]*\.(?:woff|ttf)\) format\("(?:woff|truetype)"\)/g, ""), map: null }
            : undefined,
      },
      {
        name: "cloud-image-policy",
        // Quick Entry and the menu bar's panel show no pictures from Cloud,
        // and their pages allow none.
        transformIndexHtml: (html, { filename }) =>
          /(?:quick-entry|tray)\.html$/.test(filename) ? html : withCloudImages(html, process.env),
      },
      {
        name: "desktop-development-policy",
        apply: "serve",
        transformIndexHtml: (html) =>
          html.replace(
            "connect-src 'none'",
            "connect-src 'self' ws://localhost:* http://localhost:* ws://127.0.0.1:* http://127.0.0.1:*",
          ),
      },
    ],
    build: {
      minify: "esbuild",
      rollupOptions: {
        input: {
          index: resolve("src/renderer/index.html"),
          "quick-entry": resolve("src/renderer/quick-entry.html"),
          tray: resolve("src/renderer/tray.html"),
        },
        output: {
          manualChunks(id) {
            if (
              /node_modules\/(?:@codemirror\/(?:state|view|language|commands|search|autocomplete|lint)\/|@lezer\/(?:common|highlight|lr)\/)/.test(
                id,
              )
            )
              return "editor";
            if (id.includes("node_modules/@xterm")) return "terminal";
          },
        },
      },
    },
  },
});
