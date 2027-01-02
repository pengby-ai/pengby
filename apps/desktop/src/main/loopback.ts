import { connect, createServer } from "node:net";

/**
 * Whether this computer can reach itself. Desktop and its server talk over
 * 127.0.0.1; when that is broken (no local port left to connect from, a VPN
 * or firewall that takes loopback traffic away) starting the server only
 * ends in a long wait that says nothing. So a connection to a port of our own
 * is tried first: it takes about a millisecond where all is well.
 */
export type LoopbackProblem = "ports" | "blocked";

/** No address or port left to use on this computer. */
const EXHAUSTED = new Set(["EADDRNOTAVAIL", "EADDRINUSE", "ENOBUFS"]);
/** Nothing gets to 127.0.0.1. */
const UNREACHABLE = new Set(["ENETUNREACH", "EHOSTUNREACH", "ENETDOWN", "EHOSTDOWN", "EACCES", "EPERM", "ECONNREFUSED", "ETIMEDOUT"]);

export interface LoopbackNet {
  createServer: typeof createServer;
  connect: typeof connect;
}

/** Undefined when loopback works, or when the probe cannot tell. */
export async function probeLoopback(
  wait = 2000,
  net: LoopbackNet = { createServer, connect },
  clock: () => number = Date.now,
): Promise<LoopbackProblem | undefined> {
  const server = net.createServer((socket) => socket.destroy());
  let client: ReturnType<typeof connect> | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const started = clock();
  try {
    return await new Promise<LoopbackProblem | undefined>((resolve) => {
      const failed = (error: NodeJS.ErrnoException) =>
        resolve(EXHAUSTED.has(error.code ?? "") ? "ports" : UNREACHABLE.has(error.code ?? "") ? "blocked" : undefined);
      // A timer that itself comes late means a busy computer, not a broken one.
      timer = setTimeout(() => resolve(clock() - started > wait * 1.25 ? undefined : "blocked"), wait);
      server.once("error", failed);
      server.listen({ host: "127.0.0.1", port: 0, exclusive: true }, () => {
        const address = server.address();
        if (!address || typeof address === "string") return resolve(undefined);
        client = net.connect({ host: "127.0.0.1", port: address.port });
        client.once("error", failed);
        client.once("connect", () => resolve(undefined));
      });
    });
  } finally {
    clearTimeout(timer);
    // Later errors of either end say nothing any more.
    server.on("error", () => {});
    client?.on("error", () => {});
    client?.destroy();
    server.close();
  }
}

/** What to do about it, as the window's error text knows it (`error-text.ts`). */
export const loopbackMessage: Record<LoopbackProblem, string> = {
  ports:
    "No local network port is free. Pengby and its server talk over one. Quit apps that keep many connections open, or restart this computer, then try again.",
  blocked:
    "This computer can't connect to itself. Pengby needs local connections to 127.0.0.1. A VPN, proxy or firewall may be blocking them: turn it off or allow them, then try again.",
};

/**
 * Looks at loopback before the first project opens, and again only once
 * something gave reason to doubt it: a computer that reached itself goes on
 * doing so, and a project that fails to open asks why it did.
 */
export function createLoopbackCheck(probe: () => Promise<LoopbackProblem | undefined> = probeLoopback) {
  let works = false;
  const look = async () => {
    const problem = await probe();
    works = !problem;
    if (problem) throw new Error(loopbackMessage[problem]);
  };
  return {
    /** Throws what to do about it when this computer cannot reach itself. */
    ensure: () => (works ? Promise.resolve() : look()),
    /** The network may have changed, or a server did not answer. */
    doubt() {
      works = false;
    },
    /** Why opening a project failed: loopback's problem if it has one, else
     * the failure itself. */
    async explain(failure: unknown): Promise<never> {
      await look();
      throw failure;
    },
  };
}
