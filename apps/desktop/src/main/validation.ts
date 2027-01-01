import { z } from "zod";
export const request = z.object({
  connection: z.string().max(300),
  method: z.string().max(80),
  args: z.array(z.unknown()).max(8),
});
export function bounded(value: unknown, limit = 16 * 1024 * 1024) {
  if (JSON.stringify(value)?.length > limit)
    throw new Error("Request exceeds the desktop message limit");
}
/** A picture the window drew, as the bytes of a PNG file. */
export function pngBytes(value: unknown, limit = 64 * 1024 * 1024) {
  if (!(value instanceof Uint8Array) || value.byteLength > limit) throw new Error("This picture cannot be saved.");
  const signature = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
  if (signature.some((byte, index) => value[index] !== byte)) throw new Error("This picture cannot be saved.");
  return value;
}
export function external(value: string) {
  const url = new URL(value);
  if (!["https:", "http:", "mailto:"].includes(url.protocol))
    throw new Error("Unsupported external link");
  if (url.username || url.password)
    throw new Error("Links must not contain credentials");
  if (url.protocol === "mailto:") return mailto(url);
  return url.href;
}
/** A page to pay or manage a plan on, as the account client hands it over:
 * it has checked whose page it is, and only HTTPS or this computer opens. */
export function paymentPage(value: unknown) {
  const url = new URL(external(String(value)));
  const local = url.protocol === "http:" && ["127.0.0.1", "localhost", "[::1]"].includes(url.hostname);
  if (url.protocol !== "https:" && !local) throw new Error("Unsupported payment page");
  return url.href;
}

/** A plan's or a credit pack's code in Cloud's price list. */
const productCode = z.string().regex(/^[a-z0-9_]{1,64}$/);
/** The account a window shows as it asks for a change. The account client
 * compares it with the active one and refuses any other. */
const expectedAccountId = z.string().uuid().optional();
/** What a window may ask of the account client. The renderer names what it
 * wants; addresses, tokens and a choice of account never come from it. */
const accountRequests = {
  plans: z.strictObject({ action: z.literal("plans") }),
  checkout: z.discriminatedUnion("kind", [
    z.strictObject({
      action: z.literal("checkout"),
      kind: z.literal("subscription"),
      planCode: productCode,
      interval: z.enum(["month", "year"]).optional(),
      seats: z.number().int().min(1).max(10_000).optional(),
      expectedAccountId,
    }),
    z.strictObject({ action: z.literal("checkout"), kind: z.literal("topup"), topupCode: productCode, expectedAccountId }),
    z.strictObject({ action: z.literal("checkout"), kind: z.literal("trial"), expectedAccountId }),
  ]),
  "billing-portal": z.strictObject({ action: z.literal("billing-portal"), expectedAccountId }),
  "extra-usage": z.strictObject({ action: z.literal("extra-usage"), enabled: z.boolean(), expectedAccountId }),
  privacy: z.strictObject({ action: z.literal("privacy") }),
  "update-privacy": z
    .strictObject({
      action: z.literal("update-privacy"),
      regionPolicy: z.enum(["us_eu", "global"]).optional(),
      allowTraining: z.boolean().optional(),
      expectedAccountId,
    })
    .refine((change) => change.regionPolicy !== undefined || change.allowTraining !== undefined, "Say which privacy setting changes"),
};
const otherAccountRequest = z.strictObject({
  action: z.enum(["status", "login", "cancel", "logout", "select", "routers", "select-router", "agents", "workspaces", "workspace", "create-workspace", "workspace-start", "workspace-stop", "billing", "billing-state", "usage", "web", "remote-hosts", "remote-access"]),
  id: z.string().uuid().optional(),
  name: z.string().max(200).optional(),
  configuration: z.record(z.string(), z.unknown()).optional(),
  page: z.enum(["billing", "trial", "topup", "usage", "pass", "privacy", "terms", "agents", "workspaces", "workspace-settings"]).optional(),
  device: z.boolean().optional(),
  change: z.enum(["on", "off"]).optional(),
  approvals: z.enum(["auto", "review"]).optional(),
  check: z.boolean().optional(),
});
type AccountRequest =
  | z.infer<(typeof accountRequests)[keyof typeof accountRequests]>
  | z.infer<typeof otherAccountRequest>;
export function accountInput(raw: unknown): AccountRequest {
  const action = (raw as { action?: unknown } | null)?.action;
  return typeof action === "string" && Object.hasOwn(accountRequests, action)
    ? accountRequests[action as keyof typeof accountRequests].parse(raw)
    : otherAccountRequest.parse(raw);
}
/** Fields a mail link may fill in. Some mail apps also honour `attach=`, which would attach a local file. */
const MAIL_FIELDS = new Set(["to", "cc", "bcc", "subject", "body"]);
function mailto(url: URL) {
  const at = url.href.indexOf("?");
  if (at < 0) return url.href;
  const kept = url.href
    .slice(at + 1)
    .split("&")
    .filter((field) => {
      const name = field.split("=")[0];
      try {
        return MAIL_FIELDS.has(decodeURIComponent(name).toLowerCase());
      } catch {
        return false;
      }
    });
  return url.href.slice(0, at) + (kept.length ? "?" + kept.join("&") : "");
}
export function localArgs(args: string[]) {
  const groups = new Set([
    "extension",
    "provider",
    "auth",
    "mcp",
    "agent",
    "command",
    "skill",
    "plugin",
    "schedule",
    "profile",
    "logs",
  ]);
  if (
    !Array.isArray(args) ||
    !groups.has(args[0]) ||
    args.length > 100 ||
    args.some(
      (x) => typeof x !== "string" || x.length > 100000 || x.includes("\0"),
    )
  )
    throw new Error("Unsupported desktop command");
  const denied = [
    "--workspace",
    "-w",
    "-s",
    "--trust-project",
    "--disable-project-config",
    "--chat-home",
    "--data-dir",
    "--yolo",
    "--dangerously-skip-permissions",
    "--thread",
    "--session",
    "--key",
    "--token",
    "--show-secrets",
  ];
  if (
    args.some((arg) =>
      denied.some((flag) => arg === flag || arg.startsWith(flag + "=")),
    )
  )
    throw new Error("This option is managed by the desktop");
  if (args[0] === "auth" && !["login", "logout", "list"].includes(args[1]))
    throw new Error("Use the credential form to store a key");
  return args;
}
