/**
 * Slipfork harness plugin: composition root.
 *
 *  - Autopilot: keeps the registered `conductor` session running while `.opencode/state/AUTOPILOT` is
 *    "on", and wakes it when a pull request's CI settles. Owner questions never stop it: they are
 *    `kind:human` issues blocking only their dependents.
 *
 * Uses OpenCode V2's plain `{ id, setup }` promise plugin contract so zero `node_modules` are needed.
 */
import { Autopilot, type AutopilotCtx } from "./autopilot.ts";

const TICK_MS = 20_000;

interface PluginContext extends AutopilotCtx {
  location: {
    directory: string;
    project?: { canonical?: string; directory?: string };
  };
}

export default {
  id: "slipfork.autopilot",
  async setup(ctx: PluginContext) {
    const root = String(ctx.location.project?.canonical ?? ctx.location.directory);
    // Each worktree carries a copy of this plugin: only the main checkout's instance may wake anyone.
    if (ctx.location.directory !== root) return;
    const autopilot = new Autopilot(ctx, root);
    const timer = setInterval(() => void autopilot.tick(), TICK_MS);
    return () => clearInterval(timer);
  },
};
