/** Presentation identity, deliberately independent of API protocol or model maker.
 * Compatible gateways retain their own logo; unknown/custom IDs use a neutral mark.
 */
export const providerBrands = {
  openai: "openai",
  anthropic: "anthropic",
  gemini: "gemini",
  google: "gemini",
  azure: "azure",
  "google-vertex": "vertexai",
  "github-copilot": "githubcopilot",
  "amazon-bedrock": "bedrock",
  groq: "groq",
  mistral: "mistral",
  xai: "xai",
  deepseek: "deepseek",
  togetherai: "together",
  together: "together",
  "fireworks-ai": "fireworks",
  fireworks: "fireworks",
  openrouter: "openrouter",
  cerebras: "cerebras",
  sambanova: "sambanova",
  nvidia: "nvidia",
  zai: "zai",
  deepinfra: "deepinfra",
  huggingface: "huggingface",
  perplexity: "perplexity",
  moonshotai: "moonshot",
  siliconflow: "siliconcloud",
  "siliconflow-cn": "siliconcloud",
  nebius: "nebius",
  "novita-ai": "novita",
  novita: "novita",
  "ollama-cloud": "ollama",
  ollama: "ollama",
  lmstudio: "lmstudio",
  llama: "meta",
  modelscope: "modelscope",
  upstage: "upstage",
  digitalocean: "digitalocean",
  wandb: "wandb",
  minimax: "minimax",
  qwen: "qwen",
  xiaomi: "xiaomi",
  tencent: "tencent",
  stepfun: "stepfun",
  // Maker ids as model ids spell them (`z-ai/glm-5.3`).
  "x-ai": "xai",
  mistralai: "mistral",
  "z-ai": "zai",
  meta: "meta",
  "meta-llama": "meta",
} as const;

/** A Pengby Router connected to this server: connecting one names the first
 * `router`, the next `router_2` and so on. It shows the router's own mark, the
 * one Connect gives it, not the neutral one that reads as Pengby Cloud. */
export function isRouterConnection(id?: string | null): boolean {
  return /^router(?:_\d+)?$/.test(id?.trim().toLowerCase() ?? "");
}

/** Pengby Model Runner, which runs open models on the person's own computers.
 * It is Pengby's, so it has a mark of its own rather than a company's logo. */
export function isModelRunner(id?: string | null): boolean {
  return id?.trim().toLowerCase() === "pengby-runner";
}

/** Whose mark a Pengby Cloud model shows: the maker its id starts with
 * (`z-ai/glm-5.3`), or Pengby Cloud itself when that maker has no mark here.
 * Never a gateway's: which one carries a request is Cloud's own business. */
export function cloudModelMaker(model: string): string {
  const [maker, name] = model.trim().toLowerCase().split("/");
  const brand = name ? providerBrand(maker) : undefined;
  return brand && brand !== "openrouter" ? maker : "haarness";
}

export function providerBrand(id?: string | null): string | undefined {
  const key = id?.trim().toLowerCase();
  return key && Object.hasOwn(providerBrands, key)
    ? providerBrands[key as keyof typeof providerBrands]
    : undefined;
}
