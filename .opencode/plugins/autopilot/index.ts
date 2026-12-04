/**
 * Slipfork harness plugin: composition root.
 *
 *  - Autopilot: keeps the top-level `conductor` running while `.opencode/state/AUTOPILOT` is "on".
 *    Owner questions never stop it: they are `kind:human` issues blocking only their dependents.
 *
 * Uses OpenCode V2's plain `{ id, setup }` promise plugin contract so zero `node_modules` are needed.
 */
import { Autopilot, type AutopilotCtx } from "./autopilot.ts";

const WATCHED = [
  "session.idle",
  "session.execution.succeeded",
  "session.execution.failed",
  "session.execution.interrupted",
] as const;

interface PluginContext extends AutopilotCtx {
  location: {
    directory: string;
    project?: { id?: string; directory?: string };
  };
  permission: {
    hook(
      name: "evaluate",
      cb: (event: {
        action: string;
        resources: readonly string[];
        effect: "allow" | "ask" | "deny";
        message?: string;
      }) => Promise<void> | void,
    ): Promise<{ dispose(): Promise<void> }>;
  };
  event: {
    subscribe(opts: {
      types: readonly string[];
      signal: AbortSignal;
    }): AsyncIterable<{ type: string; data?: { sessionID?: string } }>;
  };
}

export default {
  id: "slipfork.autopilot",
  async setup(ctx: PluginContext) {
    const root = String(ctx.location.project?.directory ?? ctx.location.directory);
    const autopilot = new Autopilot(ctx, root);
    const controller = new AbortController();

    void (async () => {
      try {
        for await (const event of ctx.event.subscribe({ types: WATCHED, signal: controller.signal })) {
          const sessionID = event.data?.sessionID;
          if (!sessionID) continue;
          try {
            if (event.type === "session.idle") await autopilot.onIdle(sessionID);
          } catch (error) {
            console.error("[slipfork-autopilot] event handler failed", error);
          }
        }
      } catch (error) {
        if (!controller.signal.aborted) console.error("[slipfork-autopilot] event stream failed", error);
      }
    })();

    return async () => {
      controller.abort();
      autopilot.dispose();
    };
  },
};
