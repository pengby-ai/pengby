/**
 * The model picked here, told to the server the chats run on: it keeps one
 * for its whole computer, so a phone connected to it starts from the same
 * model. The server only ever helps others by it; nothing here waits for it,
 * and a failure is nobody's concern.
 */
import type { ModelPreferenceResponse, ProviderInfo } from "@haarness/sdk";
import type { Connection } from "../shared";
import type { ModelKey } from "./model-selection";

export const SELECTED_MODEL = "selected-model.v1";
type Server = Pick<Connection, "id" | "remote"> & { info: { capabilities: string[] } };

export function createModelShare(
  call: (connection: string, method: "modelPreference" | "setModelPreference", args: unknown[]) => Promise<unknown>,
) {
  /** One at a time, so the last pick is the one that is kept. */
  let queue: Promise<unknown> = Promise.resolve();
  const offered = new Set<string>();
  const then = (work: () => Promise<unknown>) => (queue = queue.then(work).catch(() => {}));
  const keeps = (server?: Server | null): server is Server => !!server?.info.capabilities.includes(SELECTED_MODEL);
  return {
    /** The person picked `model` in a chat of `server`. */
    picked(server: Server | null | undefined, { provider, model }: ModelKey) {
      if (!keeps(server)) return queue;
      // Read now: the app's store turns the same object into the next
      // project's connection, and this may wait its turn until then.
      const { id } = server;
      void then(() => call(id, "setModelPreference", [{ provider, model }]));
      return queue;
    },
    /** This computer's own server gets the model picked before it kept one,
     * asked once; a model it has already, picked in whatever client, stays. */
    offer(server: Server | null | undefined, providers: ProviderInfo[], recent: ModelKey[]) {
      if (!keeps(server) || server.remote || offered.has(server.id)) return queue;
      const last = recent.find((key) =>
        providers.some(
          (item) => item.authenticated && item.id === key.provider && item.models.some((model) => model.id === key.model),
        ),
      );
      if (!last) return queue;
      // Both by value, as above: the store may change them before the answer.
      const { id } = server;
      const { provider, model } = last;
      offered.add(id);
      void then(async () => {
        const kept = (await call(id, "modelPreference", [])) as ModelPreferenceResponse;
        if (!kept.preference) await call(id, "setModelPreference", [{ provider, model }]);
      });
      return queue;
    },
  };
}
