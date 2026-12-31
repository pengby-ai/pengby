import assert from "node:assert/strict";
import test from "node:test";
import type * as T from "@haarness/sdk";
import {
  copyKey,
  createLocalModels,
  diskSize,
  filesLabel,
  memorySize,
  percent,
  searchHub,
  timeLeft,
} from "../src/renderer/local-models";
import { serverSections, settingsControls, settingsKeywords, settingsSections, settingsTitles } from "../src/renderer/settings-catalog";

const download = (over: Partial<T.RunnerDownload> = {}): T.RunnerDownload => ({
  id: "dl-1",
  model: "gemma3:12b",
  state: "downloading",
  totalBytes: 1_000_000_000,
  downloadedBytes: 400_000_000,
  bytesPerSecond: 20_000_000,
  ...over,
});

/** A server whose runner does what it is asked, and what it was asked. */
function serving(running = true) {
  const asked: unknown[][] = [];
  const kept = {
    running,
    installed: ["qwen3:4b"],
    downloads: [] as T.RunnerDownload[],
    hub: 0,
    fail: {} as Record<string, string | undefined>,
  };
  const status = () => ({ running: kept.running, installed: true, local: true, engine: "auto" });
  const answers: Record<string, (...args: never[]) => unknown> = {
    runnerStatus: status,
    startRunner: () => ((kept.running = true), status()),
    stopRunner: () => ((kept.running = false), status()),
    setRunnerEngine: ({ engine }: { engine: string }) => ({ ...status(), engine }),
    runnerModels: () => ({ running: kept.running, models: kept.installed.map((id) => ({ id, name: id })) }),
    runnerDownloads: () => ({ running: kept.running, downloads: kept.downloads }),
    runnerCluster: () => ({ running: kept.running, enabled: false }),
    runnerCatalog: () => (kept.hub++, { running: kept.running, models: [{ id: "gemma3:12b", name: "Gemma 3 12B" }] }),
    pullRunnerModel: ({ model }: { model: string }) => ((kept.downloads = [download({ model })]), kept.downloads[0]),
    cancelRunnerDownload: () => ((kept.downloads = []), undefined),
    unloadRunnerModel: () => undefined,
    removeRunnerModel: (id: string) => ((kept.installed = kept.installed.filter((item) => item !== id)), undefined),
  };
  const api = async <V,>(method: string, ...args: unknown[]) => {
    asked.push([method, ...args]);
    if (kept.fail[method]) throw new Error(kept.fail[method]);
    return structuredClone(answers[method](...(args as never[]))) as V;
  };
  return { api, asked, kept };
}
/** The page's models over `serving`, and what it told the app. */
function page(running = true) {
  const server = serving(running);
  const told = { changed: 0, ready: [] as string[], failed: [] as string[] };
  const models = createLocalModels({
    api: server.api,
    changed: () => told.changed++,
    ready: (model) => told.ready.push(model),
    failed: (error) => told.failed.push((error as Error).message),
    busyEvery: 5,
    every: 20,
  });
  return { ...server, told, models };
}
/** Waits until `true_` holds; the test's own time limit is the bound. */
async function until(holds: () => boolean, what: string) {
  const end = Date.now() + 5000;
  while (!holds()) {
    assert.ok(Date.now() < end, what);
    await new Promise((resolve) => setTimeout(resolve, 2));
  }
}

test("a download's progress is a share, a size and a time, and nothing it does not know", () => {
  assert.equal(percent(download()), 40);
  assert.equal(percent(download({ downloadedBytes: 5_000_000_000 })), 100);
  assert.equal(percent(download({ state: "completed", totalBytes: 0 })), 100);
  assert.equal(percent(download({ totalBytes: 0 })), undefined);
  assert.equal(timeLeft(download()), "30s");
  assert.equal(timeLeft(download({ bytesPerSecond: 8_000_000 })), "1m 15s");
  assert.equal(timeLeft(download({ bytesPerSecond: 100_000 })), "1h 40m");
  assert.equal(timeLeft(download({ bytesPerSecond: 0 })), "");
  assert.equal(timeLeft(download({ state: "verifying" })), "");
});

test("disks count in thousands and memory in 1024s, written in the person's language", () => {
  assert.equal(diskSize(2_300_000_000), "2.3 GB");
  assert.equal(diskSize(639_446_688), "639 MB");
  // German keeps the unit on the number's line.
  assert.equal(diskSize(2_300_000_000, "de"), "2,3\u00a0GB");
  assert.equal(memorySize(128 * 2 ** 30), "128 GB");
  assert.equal(filesLabel({ format: "mlx", quantization: "4bit" }), "MLX 4bit");
  assert.equal(filesLabel({ format: "gguf" }), "GGUF");
});

test("the hub is searched by name, family, ability and fit, in the interface's words too", () => {
  const hub: T.RunnerCatalogEntry[] = [
    { id: "qwen3:4b", name: "Qwen3 4B", family: "qwen3", capabilities: { tools: true, reasoning: true }, fit: "fits_fast" },
    { id: "llama3.3:70b", name: "Llama 3.3 70B", family: "llama", capabilities: { tools: true }, fit: "cluster_split" },
    { id: "embed:300m", name: "Embed 300M", family: "gemma", capabilities: { embeddings: true }, fit: "fits_fast" },
  ];
  const found = (query: string, words?: (label: string) => string) => searchHub(hub, query, words).map((model) => model.id);
  assert.equal(searchHub(hub, "  "), hub);
  assert.deepEqual(found("QWEN"), ["qwen3:4b"]);
  assert.deepEqual(found("tools"), ["qwen3:4b", "llama3.3:70b"]);
  assert.deepEqual(found("tools cluster"), ["llama3.3:70b"]);
  assert.deepEqual(found("outils", (label) => (label === "Tools" ? "Outils" : label)), ["qwen3:4b", "llama3.3:70b"]);
  assert.deepEqual(found("nothing like it"), []);
});

test("a stopped runner is asked for nothing more, and starting it reads the rest", async () => {
  const { models, asked } = page(false);
  await models.refresh();
  assert.deepEqual(asked, [["runnerStatus"]]);
  assert.equal(models.state.hub, undefined);
  await models.start();
  await until(() => !!models.state.hub, "the hub is read");
  assert.ok(models.state.status?.running);
  assert.deepEqual(models.state.installed.map((model) => model.id), ["qwen3:4b"]);
  await models.setEngine("mlx");
  assert.ok(asked.some((call) => call[0] === "setRunnerEngine" && JSON.stringify(call[1]) === '{"engine":"mlx"}'));
  await models.stop();
  assert.equal(models.state.status?.running, false);
  assert.deepEqual([models.state.installed.length, models.state.hub], [0, undefined]);
});

test("a download is followed by itself, and its model joins the lists when it ends", async (context) => {
  const { models, kept, told, asked } = page();
  context.after(models.watch());
  await until(() => !!models.state.hub, "the hub is read");
  await models.pull("gemma3:12b");
  assert.equal(models.downloadOf("gemma3:12b")?.downloadedBytes, 400_000_000);
  assert.equal(told.changed, 0);
  kept.downloads = [download({ downloadedBytes: 900_000_000 })];
  await until(() => models.downloadOf("gemma3:12b")?.downloadedBytes === 900_000_000, "progress is shown");
  kept.installed.push("gemma3:12b");
  kept.downloads = [download({ state: "completed" })];
  await until(() => told.changed > 0, "the provider's models are read again");
  assert.deepEqual(told.ready, ["gemma3:12b"]);
  assert.equal(models.downloadOf("gemma3:12b"), undefined);
  assert.deepEqual(models.state.installed.map((model) => model.id), ["qwen3:4b", "gemma3:12b"]);
  // The hub is not asked again and again meanwhile, and the end is told once.
  await new Promise((resolve) => setTimeout(resolve, 60));
  assert.equal(kept.hub, 1);
  assert.equal(told.ready.length, 1);
  assert.deepEqual(asked.filter((call) => call[0] === "pullRunnerModel"), [["pullRunnerModel", { model: "gemma3:12b" }]]);
});

test("a cancelled download is not one that failed, and one that failed says why", async (context) => {
  const { models, kept, told, asked } = page();
  context.after(models.watch());
  await models.pull("gemma3:12b");
  await models.cancel(models.downloadOf("gemma3:12b")!);
  assert.ok(asked.some((call) => call[0] === "cancelRunnerDownload" && call[1] === "dl-1"));
  assert.equal(models.underWay().length, 0);
  assert.deepEqual([told.ready, told.failed], [[], []]);
  await models.pull("gemma3:12b");
  kept.downloads = [download({ state: "failed", error: "The disk is full." })];
  await until(() => told.failed.length > 0, "the failure is told");
  assert.deepEqual(told.failed, ["The disk is full."]);
  assert.deepEqual(told.ready, []);
});

test("a model is unloaded and removed by its whole id, once however often it is pressed", async () => {
  const { models, asked, told } = page();
  await models.refresh();
  await Promise.all([models.unload("acme/coder:7b"), models.unload("acme/coder:7b")]);
  assert.deepEqual(asked.filter((call) => call[0] === "unloadRunnerModel"), [["unloadRunnerModel", "acme/coder:7b"]]);
  await models.remove(models.state.installed[0]);
  assert.deepEqual(asked.filter((call) => call[0] === "removeRunnerModel"), [["removeRunnerModel", "qwen3:4b", {}]]);
  assert.deepEqual(models.state.installed.length, 0);
  assert.equal(told.changed, 1);
  assert.equal(models.state.busy["qwen3:4b"], false);
});

test("of a model in two formats, only the files asked about are deleted", async () => {
  const { asked, told } = page();
  const kept = [
    { id: "qwen3:4b", name: "qwen3:4b", format: "gguf", loaded: true },
    { id: "qwen3:4b", name: "qwen3:4b", format: "mlx", loaded: false },
    { id: "llama3.2:3b", name: "llama3.2:3b", format: "mlx", loaded: false },
  ];
  const models = createLocalModels({
    api: async <V,>(method: string, ...args: unknown[]) => {
      asked.push([method, ...args]);
      if (method === "removeRunnerModel")
        kept.splice(kept.findIndex((model) => model.id === args[0] && model.format === (args[1] as { format: string }).format), 1);
      const answers: Record<string, unknown> = {
        runnerStatus: { running: true, installed: true, local: true },
        runnerModels: { running: true, models: kept },
        runnerDownloads: { running: true, downloads: [] },
        runnerCatalog: { running: true, models: [] },
      };
      return structuredClone(answers[method]) as V;
    },
    changed: () => told.changed++,
    ready: () => {},
    failed: (error) => told.failed.push((error as Error).message),
  });
  const here = () => models.state.installed.map((model) => [copyKey(model).trim(), model.loaded]);
  await models.refresh();
  assert.deepEqual(here(), [["qwen3:4b gguf", true], ["qwen3:4b mlx", false], ["llama3.2:3b mlx", false]]);
  await models.remove(models.state.installed[1]);
  assert.deepEqual(asked.filter((call) => call[0] === "removeRunnerModel"), [["removeRunnerModel", "qwen3:4b", { format: "mlx" }]]);
  assert.deepEqual(here(), [["qwen3:4b gguf", true], ["llama3.2:3b mlx", false]]);
});

test("a refused change leaves its button working, and a hub out of reach leaves the rest", async () => {
  const { models, kept, told } = page();
  kept.fail.runnerCatalog = "The hub is out of reach.";
  await models.refresh();
  await until(() => told.failed.length > 0, "the hub's failure is told");
  assert.deepEqual([models.state.hub, models.state.installed.length], [[], 1]);
  kept.fail.pullRunnerModel = "No such model.";
  await assert.rejects(models.pull("nope"), /No such model/);
  assert.equal(models.state.busy.nope, false);
  // Asking again asks the hub again.
  kept.fail = {};
  await models.refresh();
  await until(() => !!models.state.hub?.length, "the hub is read again");
});

test("Local models has its page in Settings, on a server that has it", () => {
  assert.ok(settingsSections.some(([, sections]) => (sections as readonly string[]).includes("local-models")));
  assert.equal(settingsTitles["local-models"], "Local models");
  assert.equal(serverSections["local-models"], "runner.v1");
  for (const word of ["gguf", "offline", "download"]) assert.ok(settingsKeywords["local-models"].includes(word), word);
  const rows = settingsControls.filter(([section]) => section === "local-models").map(([, title]) => title);
  assert.deepEqual(rows, ["Pengby Model Runner", "Engine", "Pengby Model Hub"]);
});
