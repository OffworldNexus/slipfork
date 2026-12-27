import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { chmodSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { CliToolRunner } from "../src/tool-runner.ts";
import { SlipforkTools } from "../src/tools.ts";
import { gitWorktreesSince } from "../src/worktrees.ts";
import { type Lab, binary, lab, pluginEnv, scratch, teardownLabs } from "./lab.ts";

// `exec` from a session's folder through the real CLI adapter. The first block runs the real
// `slipfork` binary from a project root with no running world: the one state this host reaches
// (no Btrfs, no VM). The second block runs a real script under /var/tmp that answers `status` with a
// status document and refuses `exec` with the CLI's own target-resolution text, which
// `crates/slipfork/tests/critical_daemon.rs` pins for a project root with no matching image.

const ONE_SERVICE = `# forkfile: 0.1
image api {
    service web {
        port 8000
        run: @uv run uvicorn app:api --port $port
    }
}
`;

/** The CLI's refusal for an exec from a project root no image's build context holds. */
const NO_TARGET =
  "error: no image's build context holds the project root\nnext: run `slipfork exec <target> -- …` with one of: api, app\n";

describe("exec from the project root, against the real binary with no running world", () => {
  let project: Lab;

  beforeAll(() => {
    project = lab(scratch());
    writeFileSync(join(project.project, "Forkfile"), ONE_SERVICE);
  });
  afterAll(() => teardownLabs());

  const tools = (services: string[]): SlipforkTools =>
    new SlipforkTools(
      project.project,
      new CliToolRunner({ binary: binary(), env: pluginEnv(project) }),
      async () => ({ directory: project.project, createdAt: 0 }),
      services,
      (since) => gitWorktreesSince(project.project, since),
    );

  test("one service: the call names it, the CLI's no-world refusal is kept, and no folder is claimed", async () => {
    const out = await tools(["web"]).execute("slipfork_exec", { command: "true" }, { sessionID: "s" });
    expect(out).toContain("error: no world is running in this project");
    expect(out).not.toContain("ran in");
    expect(out.endsWith("exit 1\nnext: call slipfork_up with {}")).toBe(true);
  });

  test("several services: exec without one runs nothing, and the answer names the status call", async () => {
    const out = await tools(["web", "worker"]).execute("slipfork_exec", { command: "true" }, { sessionID: "s" });
    expect(out).toBe(
      'slipfork_exec needs "service" to be one of web, worker. next: call slipfork_status with {}',
    );
  });
});

describe("exec with several services, through a script that answers status and the CLI's refusal", () => {
  let base = "";
  let root = "";
  let fork = "";
  let binaryPath = "";

  beforeAll(() => {
    base = mkdtempSync("/var/tmp/slipfork-exec-target-");
    mkdirSync(join(base, "project", ".forks", "f1", "api"), { recursive: true });
    mkdirSync(join(base, "project", ".forks", "f1", "worker"), { recursive: true });
    root = realpathSync(join(base, "project"));
    fork = `${root}/.forks/f1`;
    const service = (id: string) => ({
      kind: "service",
      id,
      running: true,
      folder: id,
      workdir: "/srv",
      url: null,
      changed_since_start: null,
      config_changed_since_up: null,
    });
    const status = {
      worlds: [
        {
          world: "f1",
          project: root,
          path: fork,
          url: "http://f1--project.localhost",
          forks: [],
          services: [service("api"), service("worker")],
        },
      ],
    };
    writeFileSync(join(base, "status.json"), JSON.stringify(status));
    writeFileSync(join(base, "no-target.txt"), NO_TARGET);
    const binPath = join(base, "slipfork");
    writeFileSync(
      binPath,
      `#!/bin/sh
if [ "$1" = status ]; then cat '${base}/status.json'; exit 0; fi
if [ "$1" = exec ] && [ "$2" = api ]; then cat '${base}/no-target.txt' >&2; exit 1; fi
echo "cwd=$(pwd -P)"
echo "argv=$*"
`,
    );
    chmodSync(binPath, 0o755);
    binaryPath = binPath;
  });
  afterAll(() => {
    rmSync(base, { recursive: true, force: true });
  });

  const tools = (sessions: Record<string, string>): SlipforkTools =>
    new SlipforkTools(
      root,
      new CliToolRunner({ binary: binaryPath, env: {} }),
      async (sessionID) => {
        const directory = sessions[sessionID];
        return directory === undefined ? undefined : { directory, createdAt: 0 };
      },
      ["api", "worker"],
      (since) => gitWorktreesSince(root, since),
    );

  test("exec without a service, from a service's folder, runs nothing and answers the filled call", async () => {
    const out = await tools({ api: `${fork}/api` }).execute(
      "slipfork_exec",
      { command: "echo hi" },
      { sessionID: "api" },
    );
    expect(out).toBe(
      'slipfork_exec needs "service" to be one of api, worker. next: call slipfork_exec with {"command":"echo hi","service":"api"}',
    );
    expect(out).not.toContain("cwd=");
  });

  test("the filled call runs in that service's folder, and the facts name the folder it ran in", async () => {
    const out = await tools({ worker: `${fork}/worker` }).execute(
      "slipfork_exec",
      { command: "echo hi", service: "worker" },
      { sessionID: "worker" },
    );
    expect(out).toContain(`cwd=${fork}/worker\n`);
    expect(out).toContain("argv=exec worker -- sh -c echo hi");
    expect(out.endsWith("exit 0 · service worker · running · ran in worker/ of your checkout")).toBe(true);
  });

  test("a call the CLI refused before running keeps its own next: and never says ran in", async () => {
    const out = await tools({ api: `${fork}/api` }).execute(
      "slipfork_exec",
      { command: "echo hi", service: "api" },
      { sessionID: "api" },
    );
    expect(out).toContain("error: no image's build context holds the project root");
    expect(out).not.toContain("ran in");
    expect(out.split("\n").filter((line) => line.startsWith("next:"))).toHaveLength(1);
    expect(out.endsWith("exit 1 · service api · running")).toBe(true);
  });
});
