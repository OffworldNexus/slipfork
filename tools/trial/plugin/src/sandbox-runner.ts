/**
 * The CLI adapter for the sandbox tools: spawn `slipfork` from the fork checkout, keep its output
 * bounded, and reap its process group before returning, including after a cancel.
 *
 * Cancellation stops the CLI only. Whether the world's own processes survive a killed CLI is the
 * measured question in `.opencode/state/trial-361/probes.md` (probe 6), not something this adapter
 * can promise.
 */
import { spawn } from "node:child_process";

import { BoundedCapture, type CapturedRun, type SandboxRunner } from "./trial-sandbox.ts";

export interface CliSandboxRunnerOptions {
  /** The executable `src/index.ts` resolved from `options.binary` or `PATH`. */
  readonly binary: string;
  /** The allowlisted child environment the composition root handed the plugin. */
  readonly env: Readonly<Record<string, string | undefined>>;
}

export class CliSandboxRunner implements SandboxRunner {
  constructor(private readonly options: CliSandboxRunnerOptions) {}

  run(input: {
    readonly args: readonly string[];
    readonly cwd: string;
    readonly signal?: AbortSignal;
  }): Promise<CapturedRun> {
    return new Promise((resolve, reject) => {
      const child = spawn(this.options.binary, [...input.args], {
        cwd: input.cwd,
        env: this.options.env,
        stdio: ["ignore", "pipe", "pipe"],
        detached: process.platform !== "win32",
      });
      const stdout = new BoundedCapture();
      const stderr = new BoundedCapture();
      let cancelled = false;
      const cancel = (): void => {
        cancelled = true;
        signalGroup(child.pid, "SIGTERM");
      };
      if (input.signal?.aborted) cancel();
      input.signal?.addEventListener("abort", cancel, { once: true });
      child.stdout.setEncoding("utf8");
      child.stderr.setEncoding("utf8");
      child.stdout.on("data", (chunk: string) => stdout.append(chunk));
      child.stderr.on("data", (chunk: string) => stderr.append(chunk));
      child.on("error", (error) => {
        input.signal?.removeEventListener("abort", cancel);
        reject(error);
      });
      child.on("close", (code, signal) => {
        input.signal?.removeEventListener("abort", cancel);
        // Reap anything the CLI left behind in its own process group.
        signalGroup(child.pid, "SIGKILL");
        if (cancelled) {
          reject(new Error("the command was stopped before it finished"));
          return;
        }
        resolve({
          exitCode: code ?? (signal === null ? -1 : 128),
          stdout: stdout.result(),
          stderr: stderr.result(),
        });
      });
    });
  }
}

function signalGroup(pid: number | undefined, signal: "SIGTERM" | "SIGKILL"): void {
  if (pid === undefined) return;
  try {
    process.kill(-pid, signal);
  } catch {
    // The group is already gone.
  }
}
