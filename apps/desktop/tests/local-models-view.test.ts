import assert from "node:assert/strict";
import test, { after, before } from "node:test";
import { fileURLToPath } from "node:url";
import type * as T from "@haarness/sdk";
import { createServer, type ViteDevServer } from "vite";
import solid from "vite-plugin-solid";
import type { LocalModels } from "../src/renderer/local-models";

// The page itself, built as the app builds it and rendered to HTML for each
// state its models can be in. Its buttons are pressed in the real window
// (e2e/local-models.spec.ts).
let vite: ViteDevServer;
let render: (state: Partial<LocalModels>, more?: { problem?: string; remote?: boolean }) => string;

before(async () => {
  vite = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("..", import.meta.url)),
    logLevel: "error",
    appType: "custom",
    server: { middlewareMode: true, hmr: false, ws: false, watch: null },
    optimizeDeps: { noDiscovery: true },
    // Solid's packages of components are source, built with the page.
    ssr: { noExternal: ["lucide-solid"] },
    plugins: [
      solid({ ssr: true, solid: { hydratable: false } }),
      {
        name: "page-without-its-app",
        enforce: "pre",
        load: (id) => (id.endsWith("/src/renderer/state.tsx") ? "export const useApp = () => ({ state: {} });" : undefined),
      },
    ],
  });
  const { LocalModelsView } = await vite.ssrLoadModule("/src/renderer/LocalModelsSettings.tsx");
  const { isOver } = await vite.ssrLoadModule("/src/renderer/local-models.ts");
  const { renderToString } = await vite.ssrLoadModule("solid-js/web");
  render = (state, more = {}) => {
    const whole = { installed: [], downloads: [], busy: {}, ...state };
    const underWay = () => whole.downloads.filter((download) => !isOver(download));
    const models = {
      state: whole,
      underWay,
      downloadOf: (model: string) => underWay().find((download) => download.model === model),
    };
    return renderToString(() => LocalModelsView({ models, act() {}, problem: "", remote: false, use: async () => {}, ...more }));
  };
});
after(() => vite.close());

const status = (over: Partial<T.RunnerStatus> = {}) =>
  ({
    installed: true,
    running: true,
    local: true,
    url: "http://127.0.0.1:11440",
    dashboardUrl: "http://127.0.0.1:11440/ui",
    version: "0.4.0",
    engine: "mlx",
    engines: [
      { engine: "mlx", available: true, detail: "Metal" },
      { engine: "rack", available: false, detail: "No paired computers" },
    ],
    hardware: { chip: "Apple M5 Max", gpus: ["Apple M5 Max"], memoryBytes: 128 * 2 ** 30 },
    ...over,
  }) as T.RunnerStatus;
const qwen: T.RunnerInstalledModel = {
  id: "qwen3:4b",
  name: "Qwen3 4B",
  engine: "mlx",
  format: "mlx",
  quantization: "4bit",
  sizeBytes: 2_300_000_000,
  capabilities: { tools: true, reasoning: true },
  loaded: true,
};
const hub: T.RunnerCatalogEntry[] = [
  { id: "qwen3:4b", name: "Qwen3 4B", fit: "fits_fast", installed: true },
  {
    id: "gemma3:12b",
    name: "Gemma 3 12B",
    fit: "fits_tight",
    fitDetail: "Uses most of the memory.",
    format: "gguf",
    quantization: "Q4_K_M",
    sizeBytes: 8_100_000_000,
    capabilities: { tools: true, vision: true },
  },
  { id: "deepseek-r2:671b", name: "DeepSeek R2", fit: "too_large", fitDetail: "Needs 400 GB.", capabilities: { reasoning: true } },
  { id: "embed:300m", name: "embed:300m", capabilities: { embeddings: true } },
];
/** The page as a person reads it: its words, one element after another. */
const words = (html: string) =>
  html
    .replace(/<svg[\s\S]*?<\/svg>/g, "")
    .replace(/<[^>]*>/g, "\n")
    .replace(/&amp;/g, "&")
    .split("\n")
    .map((word) => word.trim())
    .filter(Boolean);
/** The HTML of the row for `model`. */
function row(html: string, model: string) {
  const start = html.indexOf(`data-model="${model}"`);
  assert.ok(start >= 0, `${model} has a row`);
  return html.slice(html.lastIndexOf("<li", start), html.indexOf("</li>", start));
}

test("without the program the page shows how to install it, and offers nothing it cannot do", () => {
  const html = render({
    status: status({ installed: false, running: false, version: undefined, installCommand: "curl -fsSL https://pengby.com/install-runner.sh | sh" }),
  });
  const shown = words(html);
  assert.ok(shown.includes("Not installed"));
  assert.ok(shown.includes("curl -fsSL https://pengby.com/install-runner.sh | sh"));
  assert.match(html, /aria-label="Copy command"/);
  for (const absent of ["Start", "Stop", "Open dashboard", "Engine", "Models on this computer", "Pengby Model Hub"])
    assert.ok(!shown.includes(absent), absent);
});

test("a stopped runner can be started, and its models wait until then", () => {
  const shown = words(render({ status: status({ running: false }) }));
  assert.ok(shown.includes("Stopped") && shown.includes("Start"));
  assert.ok(shown.includes("Open models that run on your own computers, with no account or API key."));
  for (const absent of ["Stop", "Open dashboard", "Models on this computer"]) assert.ok(!shown.includes(absent), absent);
  assert.ok(words(render({ status: status({ running: false }), busy: { runner: true } })).includes("Starting…"));
  // Nothing is claimed before the first answer.
  assert.ok(words(render({})).includes("Checking…"));
});

test("a running runner shows its computer, its engine and its dashboard", () => {
  const html = render({ status: status(), hub });
  const shown = words(html);
  for (const word of ["Running", "0.4.0", "Stop", "Open dashboard", "Engine"]) assert.ok(shown.includes(word), word);
  // The chip is said once, though it is the GPU too.
  assert.ok(shown.includes("Apple M5 Max · 128 GB memory"), shown.join(" / "));
  // It is shown by its own mark, in full colour.
  assert.match(html, /<svg[^>]*class="brand-mark local-mark"/);
  assert.ok(!shown.includes("Cluster"));
  // The dashboard is on the server's computer, which may be another one.
  const far = render({ status: status(), hub }, { remote: true });
  assert.match(far, /Open http:\/\/127\.0\.0\.1:11440\/ui on the server's computer|Open http:\/\/127\.0\.0\.1:11440\/ui on the server&#39;s computer/);
});

test("a model on the computer says what it is and what can be done with it", () => {
  const embed: T.RunnerInstalledModel = { id: "embed:300m", name: "embed:300m", format: "gguf", engine: "ggml", capabilities: { embeddings: true } };
  const html = render({ status: status(), installed: [qwen, embed], hub });
  const loaded = row(html, "qwen3:4b");
  for (const word of ["Qwen3 4B", "qwen3:4b", "In memory", "MLX 4bit", "MLX", "2.3 GB", "Unload", "Use model"])
    assert.ok(words(loaded).includes(word), word);
  assert.match(loaded, /aria-label="Delete qwen3:4b"/);
  const idle = row(html, "embed:300m");
  // It is not in memory, its id is its name, and it cannot chat.
  assert.equal(words(idle).filter((word) => word === "embed:300m").length, 1);
  for (const absent of ["In memory", "Unload", "Use model"]) assert.ok(!words(idle).includes(absent), absent);
  // The hub names a model the runner knows only by its id.
  const unnamed = render({ status: status(), installed: [{ ...qwen, name: "qwen3:4b" }], hub });
  assert.ok(words(row(unnamed, "qwen3:4b")).includes("Qwen3 4B"));
  // What is here is not offered by the hub again.
  assert.equal(html.split('data-model="qwen3:4b"').length, 2);
  assert.ok(words(render({ status: status(), hub })).includes("No models yet. Download one from the hub below."));
});

test("a model in two formats has a row for each, and only one is in memory", () => {
  const gguf: T.RunnerInstalledModel = { ...qwen, engine: "ggml", format: "gguf", quantization: "Q4_K_M", sizeBytes: 2_500_000_000 };
  const html = render({ status: status(), installed: [gguf, { ...qwen, loaded: false }], hub });
  const [, first, second] = html.split('data-model="qwen3:4b"');
  for (const word of ["In memory", "GGUF Q4_K_M", "GGML", "2.5 GB", "Unload"]) assert.ok(words(first).includes(word), word);
  assert.match(first, /aria-label="Delete qwen3:4b \(GGUF Q4_K_M\)"/);
  for (const word of ["MLX 4bit", "MLX", "2.3 GB"]) assert.ok(words(second).includes(word), word);
  assert.match(second, /aria-label="Delete qwen3:4b \(MLX 4bit\)"/);
  assert.ok(!words(second.split("</li>")[0]).includes("In memory"));
});

test("the hub's models wear what they can do and how they fit", () => {
  const html = render({ status: status(), installed: [qwen], hub });
  const gemma = row(html, "gemma3:12b");
  for (const word of ["Fits tight", "Tools", "Vision", "GGUF Q4_K_M", "8.1 GB", "Download"]) assert.ok(words(gemma).includes(word), word);
  assert.match(gemma, /title="Uses most of the memory\."/);
  assert.match(gemma, /aria-label="Download gemma3:12b"/);
  const large = row(html, "deepseek-r2:671b");
  for (const word of ["Too large", "Reasoning", "Download anyway"]) assert.ok(words(large).includes(word), word);
  assert.match(large, /data-tone="poor"/);
  assert.ok(words(row(html, "embed:300m")).includes("Embeddings"));
  assert.ok(words(render({ status: status() })).includes("Loading models…"));
});

test("a download shows its progress in the model's row, also one the hub does not list", () => {
  const downloads: T.RunnerDownload[] = [
    { id: "dl-1", model: "gemma3:12b", state: "downloading", totalBytes: 1e9, downloadedBytes: 4e8, bytesPerSecond: 2e7 },
    { id: "dl-2", model: "acme/coder:7b", state: "queued" },
    { id: "dl-3", model: "embed:300m", state: "cancelled" },
  ];
  const html = render({ status: status(), hub, downloads });
  const gemma = row(html, "gemma3:12b");
  assert.ok(words(gemma).includes("400 MB of 1 GB · 20 MB/s · 30s left"), words(gemma).join(" / "));
  assert.match(gemma, /role="progressbar"/);
  assert.match(gemma, /aria-valuenow="40"/);
  assert.match(gemma, /width:\s*40%/);
  assert.match(gemma, /aria-label="Cancel download"/);
  assert.ok(!words(gemma).includes("Download"));
  assert.ok(words(row(html, "acme/coder:7b")).includes("Waiting"));
  // One that is over leaves its row as it was.
  assert.ok(words(row(html, "embed:300m")).includes("Download"));
});

test("a cluster names its paired computers, and is not mentioned while it is off", () => {
  const cluster: T.RunnerClusterSummary = {
    running: true,
    enabled: true,
    nodeName: "studio",
    peers: [
      { id: "n2", name: "laptop", health: "online", totalMemoryBytes: 64 * 2 ** 30 },
      { id: "n3", name: "rack-1", health: "offline" },
    ],
  };
  const shown = words(render({ status: status(), hub, cluster }));
  for (const word of ["Cluster", "2 paired computers", "laptop", "64 GB memory", "rack-1", "Offline"]) assert.ok(shown.includes(word), word);
  assert.ok(words(render({ status: status(), hub, cluster: { ...cluster, peers: cluster.peers!.slice(0, 1) } })).includes("1 paired computer"));
  assert.ok(!words(render({ status: status(), hub, cluster: { ...cluster, enabled: false } })).includes("2 paired computers"));
});

test("what went wrong is said on the page, and names cannot carry markup", () => {
  const html = render(
    { status: status(), hub, installed: [{ ...qwen, name: "<img src=x onerror=alert(1)>" }] },
    { problem: "The disk is full." },
  );
  assert.match(html, /role="alert"[^>]*>(?:<!--[^>]*-->)?The disk is full\./);
  assert.ok(!html.includes("<img src=x"));
});
