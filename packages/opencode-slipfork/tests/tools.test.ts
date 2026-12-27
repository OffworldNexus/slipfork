import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { parseStatusWorlds } from "../src/cli.ts";
import { BoundedCapture, type CapturedRun, OUTPUT_HEAD_CHARS, OUTPUT_TAIL_CHARS } from "../src/capture.ts";
import type { WorldRow } from "../src/coordinator.ts";
import { type Fleet, type Situation, renderRun } from "../src/render.ts";
import { type Accepted, type SlipforkToolName, checkInput } from "../src/tool-inputs.ts";
import { CliToolRunner } from "../src/tool-runner.ts";
import type { MainWorld } from "../src/main-world.ts";
import { SlipforkTools, readFleet } from "../src/tools.ts";
import { gitWorktreesSince } from "../src/worktrees.ts";

// Real CLI text in this file is copied from the built `slipfork` binary (no world, no btrfs) or from
// the owner lines `crates/slipfork-vcs/src/owners/{fork,lock}.rs` print. Nothing here is mocked: the
// captured runs are what a call returns, and the status documents decode through the real reader.

const ROOT = "/var/tmp/demo/.forks/feat";
const NO_WORLD_STDERR = "error: no world is running in this project\nnext: run `slipfork up` first\n";
const NOT_RUNNING_LOGS =
  "✗ 'api' is not running and has no captured logs\nnext: list recorded runs with `slipfork logs --runs`\n";
/** The owner lines a locked owned file prints (`owners/lock.rs`, `owners/fork.rs`). */
const OWNER =
  "  src/app.py belongs to @acme/platform, and this fork does not have that identity";
const REMEDY =
  "  next: stop here; only the person who made this fork can allow it, by running `slipfork fork <new-name> --as @acme/platform` themselves";

function runOf(
  exitCode: number,
  stdout = "",
  stderr = "",
  pinned: { stdout?: string[]; stderr?: string[] } = {},
): CapturedRun {
  return {
    exitCode,
    stdout: { text: stdout, elidedChars: 0, pinned: pinned.stdout ?? [], pinnedDropped: 0 },
    stderr: { text: stderr, elidedChars: 0, pinned: pinned.stderr ?? [], pinnedDropped: 0 },
  };
}

function accepted(name: SlipforkToolName, input: Record<string, unknown>, services: string[]): Accepted {
  const checked = checkInput(name, input, services);
  if (!checked.ok) throw new Error(checked.message);
  return checked;
}

/** One service row as `status --json` reports it: the real key names, and its kind. */
function service(extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    kind: "service",
    id: "api",
    running: true,
    folder: "api",
    workdir: "/project",
    url: null,
    changed_since_start: null,
    config_changed_since_up: null,
    ...extra,
  };
}

/** The checkout's world, decoded by the real `status --json` reader. */
function worldWith(services: Record<string, unknown>[]): WorldRow {
  const [world] = parseStatusWorlds(
    JSON.stringify({
      worlds: [
        {
          world: "demo--feat",
          project: ROOT,
          path: ROOT,
          url: "http://feat--demo.localhost",
          fork: "feat",
          lineage: ["demo"],
          services,
          forks: [],
        },
      ],
    }),
  );
  if (world === undefined) throw new Error("no world decoded");
  return world;
}

/** A call's situation. The world is read unless the call reported no world (then nothing is read). */
function situation(
  name: SlipforkToolName,
  run: CapturedRun,
  options: {
    input?: Record<string, unknown>;
    services?: string[];
    world?: WorldRow;
    fleet?: Fleet;
    cwd?: string;
    who?: string;
    checkoutRoot?: string;
    mainWorld?: MainWorld;
  } = {},
): Situation {
  const services = options.services ?? ["api"];
  const fleet: Fleet =
    options.fleet ??
    (options.world === undefined ? { kind: "read" } : { kind: "read", world: options.world });
  return {
    name,
    who: options.who ?? "this session's world (fork feat)",
    cwd: options.cwd ?? ROOT,
    checkoutRoot: options.checkoutRoot ?? ROOT,
    mainWorld: options.mainWorld,
    services,
    checked: accepted(name, options.input ?? {}, services),
    run,
    fleet,
  };
}

function nextLines(out: string): string[] {
  return out.split("\n").filter((line) => line.startsWith("next:"));
}

describe("a foreign name is refused, and the CLI never runs", () => {
  let base = "";
  let marker = "";
  let binary = "";

  beforeAll(() => {
    base = mkdtempSync("/var/tmp/slipfork-tools-foreign-");
    marker = join(base, "ran.marker");
    binary = join(base, "slipfork");
    // A real script: if the runner ever starts it, the marker file appears.
    writeFileSync(binary, `#!/bin/sh\necho ran > ${marker}\n`);
    chmodSync(binary, 0o755);
  });
  afterAll(() => {
    rmSync(base, { recursive: true, force: true });
  });

  const tools = (): SlipforkTools =>
    new SlipforkTools(
      base,
      new CliToolRunner({ binary, env: {} }),
      async () => ({ directory: base, createdAt: 0 }),
      ["web"],
      (since) => gitWorktreesSince(base, since),
    );
  const cases: readonly [SlipforkToolName, Record<string, unknown>, string, string][] = [
    ["slipfork_exec", { command: "pytest", world: "other" }, "world", 'slipfork_exec with {"command":"pytest"}'],
    ["slipfork_logs", { service: "web", world: "other" }, "world", 'slipfork_logs with {"service":"web"}'],
    ["slipfork_status", { world: "other" }, "world", "slipfork_status with {}"],
    ["slipfork_up", { fork: "other" }, "fork", "slipfork_up with {}"],
    ["slipfork_restart", { service: "web", project: "other" }, "project", 'slipfork_restart with {"service":"web"}'],
  ];
  for (const [name, input, key, call] of cases) {
    test(`${name} with a foreign "${key}"`, async () => {
      rmSync(marker, { force: true });
      const out = await tools().execute(name, input, { sessionID: "s" });
      expect(out).toContain(`${name} takes no "${key}"`);
      expect(out).toContain(`next: call ${call}`);
      expect(existsSync(marker)).toBe(false);
    });
  }

  test("control: an accepted call does start the script, so the marker shows a run", async () => {
    rmSync(marker, { force: true });
    await tools().execute("slipfork_status", {}, { sessionID: "s" });
    expect(existsSync(marker)).toBe(true);
  });
});

describe("a world that is not running: the CLI's line, the facts, then exactly one step", () => {
  test("exec keeps the CLI's error and replaces its shell next: with the call that starts the world", () => {
    const out = renderRun(
      situation("slipfork_exec", runOf(1, "", NO_WORLD_STDERR), {
        input: { command: "true" },
        fleet: { kind: "skipped" },
      }),
    );
    expect(out).toBe(
      [
        "--- stderr ---",
        "error: no world is running in this project",
        "exit 1",
        "next: call slipfork_up with {}",
      ].join("\n"),
    );
    expect(nextLines(out)).toHaveLength(1);
  });

  test("logs keeps the CLI's line and replaces its next: with the step", () => {
    const out = renderRun(
      situation("slipfork_logs", runOf(1, "", NOT_RUNNING_LOGS), { fleet: { kind: "skipped" } }),
    );
    expect(out).toBe(
      [
        "--- stderr ---",
        "✗ 'api' is not running and has no captured logs",
        "exit 1",
        "next: call slipfork_up with {}",
      ].join("\n"),
    );
  });

  test("restart with no world gets the same one step", () => {
    const out = renderRun(
      situation("slipfork_restart", runOf(1, "", NO_WORLD_STDERR), { fleet: { kind: "skipped" } }),
    );
    expect(out.endsWith("exit 1\nnext: call slipfork_up with {}")).toBe(true);
    expect(nextLines(out)).toHaveLength(1);
  });

  test("status with no running world names the session's world and gives the step", () => {
    const out = renderRun(situation("slipfork_status", runOf(0, '{"worlds":[]}')));
    expect(out).toBe("this session's world (fork feat) is not running. next: call slipfork_up with {}");
  });

  test("a failure that is not a missing world gets no step", () => {
    const out = renderRun(
      situation("slipfork_exec", runOf(1, "", "error: `x` is not on Btrfs\n"), { input: { command: "x" } }),
    );
    expect(out).not.toContain("slipfork_up");
    expect(nextLines(out)).toHaveLength(0);
  });
});

describe("owner lines survive the bound, keep their own next:, and suppress the tool's", () => {
  test("the lines are kept whole after a body the bound elided, and no tool next is added", () => {
    const capture = new BoundedCapture();
    capture.append(`${"x".repeat(40_000)}\n${OWNER}\n${REMEDY}\n${"y".repeat(40_000)}\n`);
    const stderr = capture.result();
    expect(stderr.elidedChars).toBeGreaterThan(0);
    expect(stderr.text).not.toContain(OWNER);
    const out = renderRun(
      situation("slipfork_exec", { exitCode: 1, stdout: runOf(1).stdout, stderr }, {
        input: { command: "pytest" },
        world: worldWith([service()]),
      }),
    );
    const lines = out.split("\n");
    expect(lines).toContain(OWNER);
    expect(lines).toContain(REMEDY);
    // The owner's own indented `next:` line is the one next line; the tool adds none.
    expect(lines.filter((line) => line.trimStart().startsWith("next:"))).toHaveLength(1);
  });

  test("a pinned line the bound kept is not printed twice", () => {
    const out = renderRun(
      situation("slipfork_exec", runOf(1, "", `${OWNER}\n${REMEDY}\n`, { stderr: [OWNER, REMEDY] }), {
        input: { command: "pytest" },
      }),
    );
    expect(out.split("\n").filter((line) => line === OWNER)).toHaveLength(1);
  });

  test("more owner lines than the pin cap: the cap is named by count", () => {
    const capture = new BoundedCapture();
    const lines = Array.from({ length: 45 }, (_, index) => OWNER.replace("src/app.py", `src/f${index}.py`));
    capture.append(`${lines.join("\n")}\n`);
    const stderr = capture.result();
    expect(stderr.pinned).toHaveLength(40);
    expect(stderr.pinnedDropped).toBe(5);
    const out = renderRun(
      situation("slipfork_exec", { exitCode: 1, stdout: runOf(1).stdout, stderr }, { input: { command: "pytest" } }),
    );
    expect(out).toContain("note: 5 more owner lines were not pinned");
  });

  test("an owner line's own next: is the one next, and a stale service still names its restart call", () => {
    const out = renderRun(
      situation(
        "slipfork_exec",
        runOf(1, "", `${OWNER}\n${REMEDY}\n`),
        { input: { command: "pytest" }, world: worldWith([service({ changed_since_start: "api/app.py" })]) },
      ),
    );
    expect(out).toContain("api started before your last edit (api/app.py); call slipfork_restart with {}");
    expect(out).toContain(REMEDY);
    expect(out.split("\n").some((line) => line === "next: call slipfork_restart with {}")).toBe(false);
  });
});

describe("stale services: the facts and one exact call", () => {
  test("a service that started before the last edit gets its line naming the call, and the one next", () => {
    const world = worldWith([service({ changed_since_start: "api/app.py" })]);
    const out = renderRun(situation("slipfork_exec", runOf(0, "ok\n"), { input: { command: "pytest" }, world }));
    expect(out).toBe(
      [
        "ok",
        "api started before your last edit (api/app.py); call slipfork_restart with {}",
        "exit 0 · service api · running · ran in api/ of your checkout",
        "next: call slipfork_restart with {}",
      ].join("\n"),
    );
  });

  test("with several services the restart call names the stale service, on exec and on status", () => {
    const world = worldWith([
      service({ changed_since_start: "api/app.py" }),
      service({ id: "worker", folder: "worker", changed_since_start: null }),
    ]);
    const exec = renderRun(
      situation("slipfork_exec", runOf(0, "ok\n"), {
        input: { command: "pytest", service: "api" },
        services: ["api", "worker"],
        world,
      }),
    );
    expect(exec).toContain('next: call slipfork_restart with {"service":"api"}');
    const status = renderRun(
      situation("slipfork_status", runOf(0, "{}"), { services: ["api", "worker"], world }),
    );
    expect(status.endsWith('next: call slipfork_restart with {"service":"api"}')).toBe(true);
  });

  test("tests that write caches do not make a service stale: the field is null", () => {
    const world = worldWith([service({ changed_since_start: null })]);
    const out = renderRun(situation("slipfork_exec", runOf(0, "3 passed\n"), { input: { command: "pytest" }, world }));
    expect(out).not.toContain("started before");
    expect(nextLines(out)).toHaveLength(0);
  });

  test("a changed Forkfile or Dockerfile names the up call, and the restart line stays", () => {
    const world = worldWith([
      service({ config_changed_since_up: "api/Dockerfile", changed_since_start: "api/app.py" }),
    ]);
    const out = renderRun(situation("slipfork_logs", runOf(0, "line\n"), { world }));
    expect(out).toContain(
      "the Forkfile or a Dockerfile changed since your last up (api/Dockerfile); call slipfork_up with {}",
    );
    expect(out.endsWith("next: call slipfork_up with {}")).toBe(true);
  });

  test("a service at the checkout root (folder .) is named by its root, and its stale call is the same", () => {
    const world = worldWith([service({ folder: ".", workdir: "/project", changed_since_start: "app.py" })]);
    const out = renderRun(
      situation("slipfork_exec", runOf(0, 'File "/project/app.py"\n'), { input: { command: "pytest" }, world }),
    );
    expect(out).toContain("note: /project in the output is the root folder of your checkout");
    expect(out).toContain("api started before your last edit (app.py); call slipfork_restart with {}");
    expect(out.endsWith("exit 0 · service api · running · ran in the root of your checkout\nnext: call slipfork_restart with {}")).toBe(true);
  });

  test("a second read that failed says the service state is unknown, and claims no stale service", () => {
    const out = renderRun(
      situation("slipfork_exec", runOf(0, "ok\n"), { input: { command: "pytest" }, fleet: { kind: "unknown" } }),
    );
    expect(out).toBe(["ok", "service state unknown", "exit 0"].join("\n"));
  });
});

describe("wrong paths: the one call that works, or a note when no call fixes it", () => {
  test("a cd into the service's own folder: the same command without it, from the real shell", () => {
    // Real `sh` output: the checkout has no `api/` folder under the working directory.
    const dir = mkdtempSync("/var/tmp/slipfork-cd-");
    const real = spawnSync("sh", ["-c", "cd api && true"], { cwd: dir, encoding: "utf8" });
    rmSync(dir, { recursive: true, force: true });
    expect(real.status).not.toBe(0);
    const out = renderRun(
      situation("slipfork_exec", runOf(real.status ?? 1, String(real.stdout), String(real.stderr)), {
        input: { command: "cd api && true" },
        world: worldWith([service()]),
      }),
    );
    expect(out).toContain("note: cd api failed: this command already starts in api/ of your checkout");
    expect(out.endsWith(`exit ${real.status} · service api · running · ran in api/ of your checkout\nnext: call slipfork_exec with {"command":"true"}`)).toBe(true);
  });

  test("a cd to another folder: a note only, and no call is offered", () => {
    const dir = mkdtempSync("/var/tmp/slipfork-cd-");
    const real = spawnSync("sh", ["-c", "cd src && true"], { cwd: dir, encoding: "utf8" });
    rmSync(dir, { recursive: true, force: true });
    const out = renderRun(
      situation("slipfork_exec", runOf(real.status ?? 1, String(real.stdout), String(real.stderr)), {
        input: { command: "cd src && true" },
        world: worldWith([service()]),
      }),
    );
    expect(out).toContain("note: cd src failed: this command already starts in api/ of your checkout");
    expect(nextLines(out)).toHaveLength(0);
    expect(out.endsWith(`exit ${real.status} · service api · running · ran in api/ of your checkout`)).toBe(true);
  });

  test("a host path in the command: the world has none, so the call uses the path under the start folder", () => {
    const out = renderRun(
      situation("slipfork_exec", runOf(1, "", "No module named x\n"), {
        input: { command: `pytest ${ROOT}/api/tests/test_a.py` },
        world: worldWith([service()]),
      }),
    );
    expect(out).toContain("note: host paths do not exist in the world; api starts in api/ of your checkout");
    expect(out.endsWith('next: call slipfork_exec with {"command":"pytest tests/test_a.py"}')).toBe(true);
  });

  test("with several services the host-path call names the service whose folder holds the path", () => {
    const out = renderRun(
      situation("slipfork_exec", runOf(1, "", "x\n"), {
        input: { command: `pytest ${ROOT}/api/tests/test_a.py`, service: "api" },
        services: ["api", "worker"],
        world: worldWith([service(), service({ id: "worker", folder: "worker" })]),
      }),
    );
    expect(out.endsWith('next: call slipfork_exec with {"command":"pytest tests/test_a.py","service":"api"}')).toBe(true);
  });

  test("a host path no service folder holds: the file is not visible to any service, and the status call", () => {
    const out = renderRun(
      situation("slipfork_exec", runOf(1, "", "cat: no such file\n"), {
        input: { command: `cat ${ROOT}/README.md` },
        world: worldWith([service()]),
      }),
    );
    expect(out).toContain("the file is not visible to any service");
    expect(out.endsWith("next: call slipfork_status with {}")).toBe(true);
  });

  test("a WORKDIR path in the output is named as the checkout folder, and the output is not rewritten", () => {
    const traceback = '  File "/project/app.py", line 3, in <module>\nNameError: x';
    const out = renderRun(situation("slipfork_logs", runOf(0, traceback), { world: worldWith([service()]) }));
    expect(out).toContain('  File "/project/app.py", line 3, in <module>');
    expect(out).toContain("note: /project in the output is the api/ folder of your checkout");
  });

  test("the status line names the host path, which does not exist in the world", () => {
    const out = renderRun(situation("slipfork_status", runOf(0, "{}"), { world: worldWith([service()]) }));
    expect(out).toContain(`host path ${ROOT}, which does not exist in the world`);
  });
});

describe("logs keeps stderr and names the folder it ran in, like exec", () => {
  test("a successful read shows stderr and the service's folder", () => {
    const out = renderRun(
      situation("slipfork_logs", runOf(0, "line\n", "warning: rotated\n"), { world: worldWith([service()]) }),
    );
    expect(out).toBe(
      [
        "line",
        "--- stderr ---",
        "warning: rotated",
        "exit 0 · service api · running · ran in api/ of your checkout",
      ].join("\n"),
    );
  });
});

describe("git is not in the world: one line, and the shell tool with the same git command", () => {
  let empty = "";

  beforeAll(() => {
    // A folder with an `api` folder in it, and a PATH that holds no git: the service's failure.
    empty = mkdtempSync("/var/tmp/slipfork-no-git-");
    mkdirSync(join(empty, "api"));
  });
  afterAll(() => {
    rmSync(empty, { recursive: true, force: true });
  });

  /** A real `/bin/sh` run from `cwd` with no git on its PATH: the output a service's shell gives. */
  function realSh(command: string, cwd: string = join(empty, "api")): CapturedRun {
    const real = spawnSync("/bin/sh", ["-c", command], { cwd, encoding: "utf8", env: { PATH: empty } });
    return runOf(real.status ?? 1, String(real.stdout), String(real.stderr));
  }

  function execOut(command: string, run: CapturedRun): string {
    return renderRun(
      situation("slipfork_exec", run, { input: { command }, world: worldWith([service()]) }),
    );
  }

  test("cd into the service, then git: the one line, and the shell tool with git's part, without the cd", () => {
    const run = realSh("cd api && git status", empty);
    expect(run.exitCode).toBe(127);
    expect(run.stderr.text).toContain("git: not found");
    const out = execOut("cd api && git status", run);
    expect(out).toContain(
      "note: git is not in the world; git works on the checkout itself, so run it with your shell tool",
    );
    expect(out.endsWith('exit 127 · service api · running · ran in api/ of your checkout\nnext: call your shell tool with {"command":"git status"}')).toBe(true);
  });

  test("git with no cd: the shell tool with the same command", () => {
    const out = execOut("git status", realSh("git status"));
    expect(out).toContain("git: not found");
    expect(out.endsWith('next: call your shell tool with {"command":"git status"}')).toBe(true);
  });

  test("git after another command is not a clean git command: the shell tool alone", () => {
    const out = execOut("echo hi && git status", realSh("echo hi && git status"));
    expect(out).toContain("hi\n");
    expect(out.endsWith("exit 127 · service api · running · ran in api/ of your checkout\nnext: call your shell tool")).toBe(true);
  });

  test("another command that is not found gets no git note and no shell tool", () => {
    const out = execOut("pytest -q", realSh("pytest -q"));
    expect(out).toContain("pytest: not found");
    expect(out).not.toContain("git is not in the world");
    expect(out).not.toContain("your shell tool");
  });
});

describe("the world rows: only services, decoded by the real reader", () => {
  test("a database row is not a service", () => {
    const world = worldWith([
      service(),
      { kind: "postgres", id: "db", running: true, folder: null, workdir: null, url: null, changed_since_start: null, config_changed_since_up: null },
    ]);
    expect(world.services.map((svc) => svc.id)).toEqual(["api"]);
  });
});

// ---------------------------------------------------------------------------------------------
// The main world's view. Status documents below have the real shape `status --json` prints from the
// project folder or from any fork: the main row's path is the project, and each fork row's project and
// path are its own checkout under `<project>/.forks/`. The real reader decodes them.
// ---------------------------------------------------------------------------------------------

const MAIN = "/var/tmp/demo";

function statusOf(forks: readonly string[]): string {
  return JSON.stringify({
    worlds: [
      {
        world: "demo",
        project: MAIN,
        path: MAIN,
        url: "http://demo.localhost",
        lineage: [],
        services: [service()],
        forks: forks.map((fork) => ({
          world: `${fork}--demo`,
          project: `${MAIN}/.forks/${fork}`,
          path: `${MAIN}/.forks/${fork}`,
          url: `http://${fork}--demo.localhost`,
          fork,
          lineage: ["demo"],
          forks: [],
          services: [],
        })),
      },
    ],
  });
}

/** The fleet a status read of the project's world gives, from the real reader. */
function mainFleet(forks: readonly string[]): Fleet {
  return readFleet(runOf(0, statusOf(forks)), MAIN, MAIN);
}

/** One call from the project folder, rendered with the fleet and the worktrees it names. */
function inMain(
  name: SlipforkToolName,
  run: CapturedRun,
  options: { input?: Record<string, unknown>; fleet: Fleet; worktrees?: string[] },
): string {
  return renderRun(
    situation(name, run, {
      input: options.input,
      fleet: options.fleet,
      cwd: MAIN,
      checkoutRoot: MAIN,
      who: "this session's world (the project's main world)",
      mainWorld: { root: MAIN, worktrees: options.worktrees ?? [] },
    }),
  );
}

const forkLine = (fork: string): string =>
  `note: this call ran in the project's main world. Fork ${fork} has its own world: to work there, first move this session with tools.opencode.session.move({"directory":"${MAIN}/.forks/${fork}"})`;
const worktreeLine = (path: string): string =>
  `note: ${path} is a git worktree with no Slipfork world: this call ran on the main checkout, not on those files. tools.opencode.worktree_create makes a worktree with a world`;

describe("the status rows: each names its own checkout", () => {
  test("from the project folder the main row is the one at the project, and the forks are under .forks/", () => {
    const fleet = mainFleet(["feat", "f2"]);
    expect(fleet.kind === "read" && fleet.world?.world).toBe("demo");
    expect(fleet.kind === "read" && fleet.forks).toEqual([
      { fork: "feat", path: `${MAIN}/.forks/feat` },
      { fork: "f2", path: `${MAIN}/.forks/f2` },
    ]);
  });

  test("from a fork the same document gives that fork's own row, and the same forks", () => {
    const fleet = readFleet(runOf(0, statusOf(["feat", "f2"])), MAIN, `${MAIN}/.forks/feat`);
    expect(fleet.kind === "read" && fleet.world?.world).toBe("feat--demo");
    expect(fleet.kind === "read" && fleet.forks).toEqual([
      { fork: "feat", path: `${MAIN}/.forks/feat` },
      { fork: "f2", path: `${MAIN}/.forks/f2` },
    ]);
  });
});

describe("the main world names the forks and worktrees the call does not run", () => {
  test("exec from the project folder names each fork, before the facts line", () => {
    const out = inMain("slipfork_exec", runOf(0, "ok\n"), {
      input: { command: "pytest" },
      fleet: mainFleet(["feat", "f2"]),
    });
    expect(out).toContain(forkLine("feat"));
    expect(out).toContain(forkLine("f2"));
    expect(out.indexOf(forkLine("feat"))).toBeLessThan(out.indexOf("exit 0"));
  });

  test("status from the project folder names the forks too", () => {
    const run = runOf(0, statusOf(["feat"]));
    const out = renderRun(
      situation("slipfork_status", run, {
        fleet: readFleet(run, MAIN, MAIN),
        cwd: MAIN,
        checkoutRoot: MAIN,
        who: "this session's world (the project's main world)",
        mainWorld: { root: MAIN, worktrees: [] },
      }),
    );
    expect(out).toContain(forkLine("feat"));
    expect(out).toContain("world demo");
  });

  test("more than three forks: two named, then the count of the rest", () => {
    const out = inMain("slipfork_exec", runOf(0, "ok\n"), {
      input: { command: "pytest" },
      fleet: mainFleet(["a", "b", "c", "d"]),
    });
    expect(out.split("\n").filter((line) => line.includes("has its own world: to work there"))).toHaveLength(2);
    expect(out).toContain("note: 2 more forks have their own world; `slipfork status` lists them");
  });

  test("a command that names a fork the status lists: the move call, not repeated, no rewrite", () => {
    const out = inMain("slipfork_exec", runOf(1, "", "No such file\n"), {
      input: { command: `cat ${MAIN}/.forks/feat/api/app.py` },
      fleet: mainFleet(["feat", "f2"]),
    });
    expect(out).toContain("note: fork feat has its own world and this command ran in the project's main world");
    expect(out).not.toContain(forkLine("feat"));
    expect(out).toContain(forkLine("f2"));
    expect(out).not.toContain("not visible to any service");
    expect(out).not.toContain("host paths do not exist");
    expect(out.endsWith(`next: call tools.opencode.session.move with {"directory":"${MAIN}/.forks/feat"}`)).toBe(true);
  });

  test("a command that names a fork the status does not list: no claim, no call, no rewrite", () => {
    const out = inMain("slipfork_exec", runOf(0, "ok\n"), {
      input: { command: `cat ${MAIN}/.forks/zz/app.py` },
      fleet: mainFleet(["feat"]),
    });
    expect(out).not.toContain("note: fork zz");
    expect(out).not.toContain("zz has its own world");
    expect(out).not.toContain("not visible to any service");
    expect(out).not.toContain("next: call");
  });

  test("a call that ran with no world: no fork lines and no worktree lines", () => {
    const out = inMain("slipfork_exec", runOf(1, "", NO_WORLD_STDERR), {
      input: { command: "pytest" },
      fleet: { kind: "skipped" },
      worktrees: [`${MAIN}/.worktrees/feat`],
    });
    expect(out).not.toContain("has its own world");
    expect(out).not.toContain("is a git worktree with no Slipfork world");
    expect(out.endsWith("exit 1\nnext: call slipfork_up with {}")).toBe(true);
  });

  test("worktrees with no world are named, and an unknown status read keeps them", () => {
    const path = `${MAIN}/.worktrees/feat`;
    const out = inMain("slipfork_exec", runOf(0, "ok\n"), {
      input: { command: "pytest" },
      fleet: { kind: "unknown" },
      worktrees: [path],
    });
    expect(out).toContain("service state unknown");
    expect(out).toContain(worktreeLine(path));
  });

  test("more than three worktrees: two lines, then the count of the rest", () => {
    const out = inMain("slipfork_exec", runOf(0, "ok\n"), {
      input: { command: "pytest" },
      fleet: mainFleet([]),
      worktrees: ["/w/a", "/w/b", "/w/c", "/w/d"],
    });
    expect(out.split("\n").filter((line) => line.includes("is a git worktree with no Slipfork world"))).toHaveLength(2);
    expect(out).toContain("note: 2 more git worktrees have no Slipfork world; `git worktree list` lists them");
  });

  test("a command that names a no-world worktree: no rewrite and no call", () => {
    const path = `${MAIN}/.worktrees/feat`;
    const out = inMain("slipfork_exec", runOf(0, "ok\n"), {
      input: { command: `cat ${path}/README.md` },
      fleet: mainFleet([]),
      worktrees: [path],
    });
    expect(out).toContain(worktreeLine(path));
    expect(out).not.toContain("not visible to any service");
    expect(out).not.toContain("next: call");
  });
});

describe("bounded output", () => {
  test("keeps the head and the tail and counts the elided middle", () => {
    const capture = new BoundedCapture();
    const chunk = "x".repeat(1000);
    for (let index = 0; index < 100; index += 1) capture.append(chunk);
    const result = capture.result();
    expect(result.text.length).toBeLessThan(OUTPUT_HEAD_CHARS + OUTPUT_TAIL_CHARS + 100);
    expect(result.elidedChars).toBe(100_000 - OUTPUT_HEAD_CHARS - OUTPUT_TAIL_CHARS);
  });

  test("short output passes through whole, with nothing pinned", () => {
    const capture = new BoundedCapture();
    capture.append("hello\n");
    expect(capture.result()).toEqual({ text: "hello\n", elidedChars: 0, pinned: [], pinnedDropped: 0 });
  });

  test("an owner line split across two chunks is pinned whole", () => {
    const capture = new BoundedCapture();
    capture.append("log\n  src/a.py belongs to @acme/pla");
    capture.append("tform, and this fork does not have that identity\n");
    expect(capture.result().pinned).toEqual([
      "  src/a.py belongs to @acme/platform, and this fork does not have that identity",
    ]);
  });
});
