import type * as T from "@haarness/sdk";
import { createStore, reconcile, unwrap } from "solid-js/store";

/** Servers that say this answer `/v1/runner/*`. */
export const RUNNER = "runner.v1";
/** The provider whose models Pengby Model Runner runs. */
export const RUNNER_PROVIDER = "pengby-runner";
/** The runner's engines by the names people see. */
export const engineNames: Record<T.RunnerEngine, string> = { auto: "Auto", mlx: "MLX", ggml: "GGML", rack: "Rack" };

/** The words on a model's badge for how it would run, and how good that is. */
export const fits: Record<T.RunnerFit, { label: string; tone: "good" | "fair" | "poor" } | undefined> = {
  fits_fast: { label: "Fits fast", tone: "good" },
  fits_tight: { label: "Fits tight", tone: "fair" },
  hybrid_offload: { label: "Partly on GPU", tone: "fair" },
  ssd_stream: { label: "From disk", tone: "fair" },
  cluster_split: { label: "Cluster", tone: "fair" },
  too_large: { label: "Too large", tone: "poor" },
  unknown: undefined,
};
/** What a model can do, as badges name it. */
const abilities = [
  ["tools", "Tools"],
  ["reasoning", "Reasoning"],
  ["vision", "Vision"],
  ["embeddings", "Embeddings"],
] as const;
/** Interface text looked up by value, for the catalog check. */
export const localModelKeys = [
  ...Object.values(fits).flatMap((fit) => (fit ? [fit.label] : [])),
  ...abilities.map(([, label]) => label),
];

export const capabilityLabels = (able: T.RunnerCapabilities | undefined) =>
  abilities.filter(([name]) => able?.[name]).map(([, label]) => label);

/** "MLX 4bit": the files a model comes in. */
export const filesLabel = (model: { format?: string; quantization?: string }) =>
  [model.format?.toUpperCase(), model.quantization].filter(Boolean).join(" ");

/** Tells a model's files apart from those of the same model in another
 * format, which has the same id. */
export const copyKey = (model: { id: string; format?: string; quantization?: string }) =>
  [model.id, model.format, model.quantization].join(" ");

/** A size as disks and downloads are sold: 1 GB is a thousand million bytes. */
export function diskSize(bytes: number, language = "en") {
  const [unit, value] =
    bytes >= 1e9 ? (["gigabyte", bytes / 1e9] as const) : bytes >= 1e6 ? (["megabyte", bytes / 1e6] as const) : (["kilobyte", bytes / 1e3] as const);
  return new Intl.NumberFormat(language, {
    style: "unit",
    unit,
    maximumFractionDigits: unit === "gigabyte" ? 1 : 0,
  }).format(value);
}
/** Memory as computers are sold: 1 GB is 2^30 bytes. */
export const memorySize = (bytes: number, language = "en") =>
  new Intl.NumberFormat(language, { style: "unit", unit: "gigabyte", maximumFractionDigits: 0 }).format(bytes / 2 ** 30);

export const isOver = (download: T.RunnerDownload) =>
  ["completed", "cancelled", "failed"].includes(download.state);

/** How much of a download is here, 0 to 100; undefined while its size is
 * unknown. */
export function percent(download: T.RunnerDownload) {
  if (download.state === "completed") return 100;
  const total = download.totalBytes ?? 0;
  if (total <= 0) return undefined;
  return Math.floor(Math.min(1, Math.max(0, (download.downloadedBytes ?? 0) / total)) * 100);
}

/** The wait left at the present speed ("1m 15s"); empty when that says
 * nothing. */
export function timeLeft(download: T.RunnerDownload) {
  const speed = download.bytesPerSecond ?? 0;
  const left = (download.totalBytes ?? 0) - (download.downloadedBytes ?? 0);
  if (download.state !== "downloading" || speed < 1 || left <= 0) return "";
  const seconds = Math.ceil(left / speed);
  const two = (value: number) => String(value).padStart(2, "0");
  if (seconds < 60) return `${seconds}s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ${two(seconds % 60)}s`;
  return `${Math.floor(seconds / 3600)}h ${two(Math.floor((seconds % 3600) / 60))}m`;
}

/** The hub's models that match every word of `query`, by name, id, family,
 * what they can do or how they fit. `words` gives the badges as they read in
 * the person's language. */
export function searchHub(models: T.RunnerCatalogEntry[], query: string, words: (label: string) => string = (label) => label) {
  const wanted = query.toLocaleLowerCase().split(/\s+/).filter(Boolean);
  if (!wanted.length) return models;
  return models.filter((model) => {
    const labels = [...capabilityLabels(model.capabilities), fits[model.fit ?? "unknown"]?.label ?? ""];
    const text = [model.id, model.name, model.family, filesLabel(model), ...labels, ...labels.map(words)]
      .join(" ")
      .toLocaleLowerCase();
    return wanted.every((word) => text.includes(word));
  });
}

export interface LocalModels {
  status?: T.RunnerStatus;
  installed: T.RunnerInstalledModel[];
  /** The hub's models; undefined until they are read. */
  hub?: T.RunnerCatalogEntry[];
  downloads: T.RunnerDownload[];
  cluster?: T.RunnerClusterSummary;
  /** What is being done, by the model or "runner". */
  busy: Record<string, boolean>;
}

/** The runner the open project's server has, kept current while someone
 * looks: each second as a download runs, seldom otherwise. */
export function createLocalModels(deps: {
  api: <V>(method: string, ...args: unknown[]) => Promise<V>;
  /** Models came or went, so the provider's list is read again. */
  changed: () => void;
  /** A model's download ended with the model here. */
  ready: (model: string) => void;
  /** Something failed; nothing after a read that worked. */
  failed: (error: unknown) => void;
  busyEvery?: number;
  every?: number;
}) {
  const [state, set] = createStore<LocalModels>({ installed: [], downloads: [], busy: {} });
  let timer: ReturnType<typeof setTimeout> | undefined;
  let watching = false;
  let allAt = 0;
  /** Counts what changed the lists, so an older read does not undo it. */
  let revision = 0;
  const underWay = () => state.downloads.filter((download) => !isOver(download));

  function landDownloads(next: T.RunnerDownload[]) {
    const before = underWay().map((download) => ({ ...unwrap(download) }));
    set("downloads", reconcile(next, { key: "id" }));
    let ended = false;
    for (const download of before) {
      const now = next.find((item) => item.id === download.id);
      if (now && !isOver(now)) continue;
      ended = true;
      if (now?.state === "completed") deps.ready(download.model);
      else if (now?.state === "failed") deps.failed(new Error(now.error || download.model));
    }
    return ended;
  }
  async function readAll() {
    const current = revision;
    allAt = Date.now();
    const status = await deps.api<T.RunnerStatus>("runnerStatus");
    if (current !== revision) return;
    set("status", reconcile(status));
    if (!status.running) {
      set({ installed: [], downloads: [], cluster: undefined, hub: undefined });
      return;
    }
    const [models, downloads, cluster] = await Promise.all([
      deps.api<T.RunnerModelsResponse>("runnerModels"),
      deps.api<T.RunnerDownloadsResponse>("runnerDownloads"),
      // The rest is worth showing without the cluster.
      deps.api<T.RunnerClusterSummary>("runnerCluster").catch(() => undefined),
    ]);
    if (current !== revision) return;
    // By place: two copies of a model share an id.
    set("installed", reconcile(models.models, { key: null, merge: true }));
    set("cluster", reconcile(cluster));
    if (landDownloads(downloads.downloads)) deps.changed();
    if (!state.hub) void readHub().catch(deps.failed);
  }
  let hubRead: Promise<void> | undefined;
  /** The hub's list, which the runner may have to fetch first. */
  function readHub() {
    hubRead ??= deps
      .api<T.RunnerCatalogResponse>("runnerCatalog")
      .then((catalog) => set("hub", catalog.running ? catalog.models : undefined))
      .catch((error) => {
        // An empty list until someone asks again: a hub out of reach is not
        // asked every few seconds.
        set("hub", []);
        throw error;
      })
      .finally(() => (hubRead = undefined));
    return hubRead;
  }
  async function readDownloads() {
    const current = revision;
    const { downloads } = await deps.api<T.RunnerDownloadsResponse>("runnerDownloads");
    if (current !== revision || !landDownloads(downloads)) return;
    await readAll();
    deps.changed();
  }
  function plan() {
    clearTimeout(timer);
    if (!watching) return;
    timer = setTimeout(
      () => {
        const all = !underWay().length || Date.now() - allAt >= (deps.every ?? 5000);
        // A read that failed is tried again; it says so only the first time
        // it is asked for.
        void (all ? readAll() : readDownloads()).catch(() => {}).finally(plan);
      },
      underWay().length ? (deps.busyEvery ?? 1000) : (deps.every ?? 5000),
    );
  }
  /** Does `work` for `name` once however often it is pressed, then reads
   * everything again. */
  async function change<V>(name: string, work: () => Promise<V>, land?: (value: V) => void) {
    if (state.busy[name]) return;
    set("busy", name, true);
    try {
      const value = await work();
      revision++;
      land?.(value);
      await readAll();
    } finally {
      set("busy", name, false);
      plan();
    }
  }
  const landStatus = (status: T.RunnerStatus) => set("status", reconcile(status));
  return {
    state,
    underWay,
    /** The download of `model` that is not over. */
    downloadOf: (model: string) => underWay().find((download) => download.model === model),
    refresh: async () => {
      set("hub", undefined);
      await readAll();
      plan();
    },
    start: () => change("runner", () => deps.api<T.RunnerStatus>("startRunner"), landStatus),
    stop: () => change("runner", () => deps.api<T.RunnerStatus>("stopRunner"), landStatus),
    setEngine: (engine: T.RunnerEngine) =>
      change("runner", () => deps.api<T.RunnerStatus>("setRunnerEngine", { engine }), landStatus),
    pull: (model: string) =>
      change(
        model,
        () => deps.api<T.RunnerDownload>("pullRunnerModel", { model }),
        (download) => set("downloads", (list) => [...list.filter((item) => item.id !== download.id), download]),
      ),
    cancel: (download: T.RunnerDownload) =>
      change(
        download.model,
        () => deps.api<void>("cancelRunnerDownload", download.id),
        () => set("downloads", (list) => list.filter((item) => item.id !== download.id)),
      ),
    unload: (model: string) => change(model, () => deps.api<void>("unloadRunnerModel", model)),
    /** Deletes these files of a model; its files in another format stay. */
    remove: (model: T.RunnerInstalledModel) =>
      change(
        model.id,
        () => deps.api<void>("removeRunnerModel", model.id, model.format ? { format: model.format } : {}),
        () => {
          set("installed", (list) => list.filter((item) => item.id !== model.id || item.format !== model.format));
          deps.changed();
        },
      ),
    /** Reads everything and keeps it current until the returned function is
     * called. */
    watch() {
      watching = true;
      void readAll().catch(deps.failed).finally(plan);
      return () => {
        watching = false;
        clearTimeout(timer);
      };
    },
  };
}
export type LocalModelsControl = ReturnType<typeof createLocalModels>;
