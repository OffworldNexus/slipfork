/**
 * Lab journeys against the real `slipfork` binary built from this workspace.
 *
 * The CLI journey drives the coordinator; the opt-in live fork/drop journey runs only when
 * `SLIPFORK_TEST_ROOT` points at a Btrfs mount. Shared helpers live in `lab.ts`; the plugin's
 * composition-root and tool journeys live in `plugin-journey.test.ts`.
 */
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, rmSync, statfsSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { afterAll, expect, test } from "bun:test";

import { CliSlipforkGateway } from "../src/cli.ts";
import {
  type ShellCreateBefore,
  SlipforkWorktreeCoordinator,
  forkDirectory,
} from "../src/coordinator.ts";
import { binary, git, lab, refusal, scratch, teardownLabs } from "./lab.ts";

afterAll(() => teardownLabs(), 60_000);

const BTRFS_MAGIC = 2435016766;

test("lab refuses a runtime that already holds a daemon socket", () => {
  const root = scratch();
  try {
    const runtime = join(root, "runtime");
    mkdirSync(runtime, { recursive: true, mode: 0o700 });
    const socket = join(runtime, "daemon.sock");
    writeFileSync(socket, "");
    expect(() => lab(root)).toThrow(
      /refusing to reuse a live daemon .*; next: rm .*daemon\.sock/,
    );
    expect(() => lab(root)).toThrow(`next: rm ${socket} and rerun \`bun test\``);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

// ---------------------------------------------------------------------------------------------
// One real-CLI journey: refusal remedies equal the binary's own document, and routing is exact.
// ---------------------------------------------------------------------------------------------

test("real CLI journey: refusals, listing, shell exports, and a restart that keeps the fork", async () => {
  const probe = lab(scratch());

  // The refusal message must equal the CLI's own `message\nnext:` document from this binary.
  // A Forkfile makes the CLI read the project and then find no world: the refusal is the no-world one.
  writeFileSync(join(probe.project, "Forkfile"), "# forkfile: 0.1\n");
  const decoded = refusal(["fork", "feat", "--json"], probe.project, probe.env);
  const forkError = await probe.coordinator
    .createFork({
      sourceDirectory: probe.project,
      directory: join(probe.project, ".forks", "feat"),
    })
    .then(() => undefined, (reason: Error) => reason);
  // No world runs in this project, so the CLI refuses the fork with its no-world line. The plugin keeps
  // that line and replaces its `next:` with the step that starts the world.
  expect(decoded).toContain("no world is running in this project");
  const [reason] = decoded.split("\nnext: ");
  expect(forkError?.message).toBe(
    `slipfork fork 'feat' failed: ${reason}\nnext: start the project's world (call slipfork_up with {}, or run \`slipfork up\` in ${probe.project}), then create the worktree again`,
  );
  expect(existsSync(join(probe.project, ".forks"))).toBe(false);

  await expect(probe.coordinator.listForks(probe.project)).resolves.toEqual([
    { directory: probe.project, type: "root" },
  ]);

  const decodedDrop = refusal(["drop", "feat", "--json", "--force"], probe.project, probe.env);
  const dropError = await probe.coordinator
    .removeFork({ directory: forkDirectory(probe.project, "feat"), force: true })
    .then(() => undefined, (reason: Error) => reason);
  expect(dropError?.message).toBe(`slipfork drop 'feat' failed: ${decodedDrop}`);

  // A real fork of a git root, made as the daemon makes one: the root's repository and Forkfile are
  // copied, then the fork makes one commit only it holds. The CLI refuses that commit without Btrfs.
  const feat = forkDirectory(probe.project, "feat");
  writeFileSync(join(probe.project, "Forkfile"), "# forkfile: 0.1\n");
  git(probe.project, ["init", "-q", "-b", "main"]);
  git(probe.project, ["add", "Forkfile"]);
  git(probe.project, ["commit", "-q", "-m", "drop fixture"]);
  mkdirSync(feat, { recursive: true });
  writeFileSync(join(feat, "Forkfile"), "# forkfile: 0.1\n");
  const copied = spawnSync("cp", ["-a", join(probe.project, ".git"), join(feat, ".git")]);
  if (copied.status !== 0) throw new Error(`cp of the root's .git failed: ${String(copied.stderr)}`);
  writeFileSync(join(feat, "only-in-fork.txt"), "only in the fork\n");
  git(feat, ["add", "only-in-fork.txt"]);
  git(feat, ["commit", "-q", "-m", "only in the fork"]);

  // A created fork (recorded by the coordinator) exports its world and URL verbatim.
  const checkout = probe.coordinator.adoptFork({
    fork: "feat",
    world: "feat--demo",
    project: forkDirectory(probe.project, "feat"),
    url: "http://feat--demo.localhost",
  });
  mkdirSync(join(checkout, "src"), { recursive: true });
  const event: ShellCreateBefore = {
    command: "pytest -q",
    cwd: join(checkout, "src"),
    timeout: 30_000,
    shell: "/bin/bash",
    env: {},
  };
  expect(await probe.coordinator.routeShell(event)).toEqual({
    kind: "routed",
    fork: "feat",
    world: "feat--demo",
  });
  expect(event.env).toEqual({
    SLIPFORK_WORLD: "feat--demo",
    SLIPFORK_URL: "http://feat--demo.localhost",
  });
  expect(event.command).toBe("pytest -q");
  expect(event.shell).toBe("/bin/bash");

  const outside = { ...event, cwd: join(probe.project, "src"), env: {} };
  expect(await probe.coordinator.routeShell(outside)).toEqual({
    kind: "untouched",
    reason: "not-a-fork",
  });
  expect(outside.env).toEqual({});

  // A fork this coordinator did not create, with no world running: the CLI's fork list is read once,
  // the fork stays unknown, and the hook exports nothing.
  const stranger = { ...event, cwd: join(probe.project, ".forks", "other", "src"), env: {} };
  expect(await probe.coordinator.routeShell(stranger)).toEqual({
    kind: "untouched",
    reason: "world-unknown",
  });
  expect(stranger.env).toEqual({});

  // A restart leaves the fork in place: nothing runs at unload, and the checkout is still a git
  // repository with the commit only it holds. A fresh coordinator, with no memory of the fork, asks the
  // CLI to drop it by directory. Without `-f` the CLI refuses the commit, so the checkout stays, and the
  // error keeps the CLI's `next:` command.
  expect(git(checkout, ["cat-file", "-t", "HEAD"])).toBe("commit");
  const restarted = new SlipforkWorktreeCoordinator(
    probe.project,
    new CliSlipforkGateway({ binary: binary(), env: probe.env }),
  );
  const refused = await restarted
    .removeFork({ directory: checkout, force: false })
    .then(() => undefined, (failure: Error) => failure);
  expect(refused?.message).toContain("has commits that exist only in it");
  expect(refused?.message).toMatch(/\nnext: git -C /);
  expect(existsSync(checkout)).toBe(true);
  expect(git(checkout, ["cat-file", "-t", "HEAD"])).toBe("commit");
}, 60_000);

// ---------------------------------------------------------------------------------------------
// Live Btrfs journey (opt-in).
// ---------------------------------------------------------------------------------------------

function liveRoot(): string {
  const root = process.env.SLIPFORK_TEST_ROOT;
  if (root === undefined || root.length === 0) {
    throw new Error(
      "live fork journey needs SLIPFORK_TEST_ROOT on a Btrfs mount; next: mount a loop-backed Btrfs file and set SLIPFORK_TEST_ROOT=/mnt/slipfork-live",
    );
  }
  if (statfsSync(root).type !== BTRFS_MAGIC) {
    throw new Error(
      `${root} is not Btrfs; next: mount a loop-backed Btrfs file and set SLIPFORK_TEST_ROOT to it`,
    );
  }
  return root;
}

test.skipIf(process.env.SLIPFORK_TEST_ROOT === undefined)(
  "live fork boots its own world and drop reaps it",
  async () => {
    const probe = lab(liveRoot());
    const { project, coordinator } = probe;
    try {
      const created = await coordinator.createFork({
        sourceDirectory: project,
        directory: join(project, ".forks", "feat"),
      });
      expect(created.directory).toBe(forkDirectory(project, "feat"));
      // A coordinator with no memory of the fork (a plugin loaded after a restart) finds its world once,
      // from the CLI's own fork list, exports it to the shell command, lists it, and removes it by directory.
      const restarted = new SlipforkWorktreeCoordinator(
        project,
        new CliSlipforkGateway({ binary: binary(), env: probe.env }),
      );
      const event: ShellCreateBefore = {
        command: "true",
        cwd: created.directory,
        timeout: 1_000,
        shell: "/bin/sh",
        env: {},
      };
      expect(await restarted.routeShell(event)).toMatchObject({ kind: "routed", fork: "feat" });
      expect(event.env.SLIPFORK_WORLD).toMatch(/^feat--/);
      const listed = await restarted.listForks(project);
      expect(listed.some((entry) => entry.directory === created.directory)).toBe(true);
      await restarted.removeFork({ directory: created.directory, force: true });
      const after = await restarted.listForks(project);
      expect(after.some((entry) => entry.directory === created.directory)).toBe(false);
    } finally {
      await coordinator
        .removeFork({ directory: forkDirectory(project, "feat"), force: true })
        .catch(() => undefined);
    }
  },
  180_000,
);
