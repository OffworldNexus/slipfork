/**
 * Pure contract tests: JSON documents copied from the shipped `slipfork --json` output, the
 * binary lookup against a real executable script on disk, and the coordinator's path rules.
 */
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "bun:test";

import {
  decodeCliFailure,
  flattenForkRows,
  parseForkedWorld,
  parseStatusWorlds,
  resolveBinary,
} from "../src/cli.ts";
import { forkDirectory, forkFromCheckout, projectRootOf } from "../src/coordinator.ts";

function scratch(prefix: string): string {
  return mkdtempSync(join("/var/tmp", `${prefix}-`));
}

describe("slipfork CLI documents", () => {
  test("fork success names the world and its URL", () => {
    const forked = parseForkedWorld(
      JSON.stringify({
        fork: "feat-auth",
        world: "feat-auth--demo",
        project: "/projects/demo/.forks/feat-auth",
        url: "http://feat-auth--demo.localhost",
        elapsed_ms: 42,
      }),
      "feat-auth",
    );
    expect(forked.world).toBe("feat-auth--demo");
    expect(forked.url).toBe("http://feat-auth--demo.localhost");
  });

  test("failure keeps the CLI's message and next remedy verbatim", () => {
    const failure = JSON.stringify({
      error: {
        code: "not-btrfs",
        message: "`/projects/demo` is not a Btrfs subvolume",
        next: "cd ~/slipfork, then run `slipfork fork` there",
      },
    });
    expect(decodeCliFailure(failure)).toBe(
      "`/projects/demo` is not a Btrfs subvolume\n" +
        "next: cd ~/slipfork, then run `slipfork fork` there",
    );
  });

  test("status nests forks under their parent world", () => {
    const rows = parseStatusWorlds(
      JSON.stringify({
        worlds: [
          {
            project: "/projects/demo",
            path: "/projects/demo",
            world: "demo",
            url: "http://demo.localhost",
            forks: [
              {
                project: "/projects/demo/.forks/feat-auth",
                path: "/projects/demo/.forks/feat-auth",
                world: "feat-auth--demo",
                fork: "feat-auth",
                url: "http://feat-auth--demo.localhost",
              },
            ],
          },
        ],
      }),
    );
    const flat = flattenForkRows(rows);
    expect(flat.map((row) => row.world)).toEqual(["demo", "feat-auth--demo"]);
    expect(flat[1]?.fork).toBe("feat-auth");
  });
});

describe("the project root a session reports", () => {
  test("the main folder and a fork folder give the same project, at every fork level", () => {
    expect(projectRootOf("/p/notes")).toBe("/p/notes");
    expect(projectRootOf("/p/notes/")).toBe("/p/notes");
    expect(projectRootOf("/p/notes/.forks/feat")).toBe("/p/notes");
    expect(projectRootOf("/p/notes/.forks/feat/")).toBe("/p/notes");
    expect(projectRootOf("/p/notes/.forks/a/.forks/b")).toBe("/p/notes");
  });

  test("a folder that is not a fork checkout is its own project", () => {
    expect(projectRootOf("/p/notes/.forks")).toBe("/p/notes/.forks");
    expect(projectRootOf("/p/notes/src/.forks-old")).toBe("/p/notes/src/.forks-old");
  });
});

describe("slipfork --json streams", () => {
  // Captured on the lab VM: `slipfork fork cap --json` and `slipfork drop cap --json`, copied from the
  // `== fork` and `== drop` sections of /var/tmp/362-agent-tutorial-target/forkjson.log. The fork stream
  // keeps a representative subset of its event lines (plan, started/finished, a log line, ready) and the
  // CLI's real result line; the `• owners` lines are stderr and are left out.
  const forkStream = [
    '{"event":"plan","rows":[{"kind":"fork","name":"snapshot"},{"kind":"git","name":"branch cap"},{"kind":"image","name":"api"},{"kind":"image","name":"front"},{"kind":"resource","name":"pg"},{"kind":"setup","name":"uv sync"},{"kind":"setup","name":"pnpm install"},{"kind":"service","name":"web"},{"kind":"service","name":"front"}],"total":9}',
    '{"event":"started","kind":"fork","label":"snapshotting cap","name":"snapshot","step":1,"total":9}',
    '{"detail":"project + world data","elapsed_ms":152,"event":"finished","kind":"fork","label":"snapshot","name":"snapshot","step":1,"total":9}',
    '{"event":"started","kind":"git","label":"switching the fork to cap","name":"branch cap","step":2,"total":9}',
    '{"event":"log","label":"Resource pg","line":"2026-12-27 09:17:46.064 UTC [1] LOG:  database system is ready to accept connections","name":"pg","step":3,"stream":"stderr","total":7,"ts_ms":1798363066168}',
    '{"detail":"started","duration_ms":2953,"elapsed_ms":2953,"event":"finished","kind":"service","name":"front","run_id":"c3ac8f","state":"ready"}',
    '{"event":"ready","fork":"cap","pods_dir":"/run/user/1000/slipfork/pods/cap--notes","url":"http://cap--notes.localhost","world":"cap--notes"}',
    '{"elapsed_ms":3739,"fork":"cap","identities":[],"project":"/var/lib/slipfork/trial-361-walk362/notes/.forks/cap","snapshot_ms":152,"url":"http://cap--notes.localhost","world":"cap--notes"}',
  ].join("\n");
  const dropStream = [
    '{"event":"plan","rows":[{"kind":"stop","name":"cap"},{"kind":"delete","name":"cap"}],"total":2}',
    '{"event":"started","kind":"stop","label":"stopping cap","name":"cap","step":1,"total":2}',
    '{"detail":"pods stopped","elapsed_ms":181,"event":"finished","kind":"stop","label":"stopped","name":"cap","step":1,"total":2}',
    '{"event":"started","kind":"delete","label":"deleting cap","name":"cap","step":2,"total":2}',
    '{"detail":"project + world data","elapsed_ms":78,"event":"finished","kind":"delete","label":"deleted","name":"cap","step":2,"total":2}',
    '{"dropped":"cap","elapsed_ms":292}',
  ].join("\n");
  const refusal = JSON.stringify({
    error: {
      code: "dirty-fork",
      message: "fork cap has uncommitted changes",
      next: "commit and push the fork's work, then drop it again; a fork with work is dropped by hand with -f",
    },
  });

  test("fork reads the real stream: events first, then the result", () => {
    expect(parseForkedWorld(forkStream, "cap")).toEqual({
      fork: "cap",
      world: "cap--notes",
      project: "/var/lib/slipfork/trial-361-walk362/notes/.forks/cap",
      url: "http://cap--notes.localhost",
    });
    expect(decodeCliFailure(forkStream)).toBeUndefined();
  });

  test("a successful drop stream carries no failure", () => {
    expect(decodeCliFailure(dropStream)).toBeUndefined();
  });

  test("a refusal after the progress events keeps the CLI's message and remedy", () => {
    const dropRefused = [dropStream.split("\n")[0], refusal].join("\n");
    expect(decodeCliFailure(dropRefused)).toBe(
      "fork cap has uncommitted changes\n" +
        "next: commit and push the fork's work, then drop it again; a fork with work is dropped by hand with -f",
    );
    expect(() => parseForkedWorld(dropRefused, "cap")).toThrow("fork cap has uncommitted changes");
  });

  test("events with no result are not a document", () => {
    expect(() => parseStatusWorlds(dropStream.split("\n")[0] ?? "")).toThrow(
      "slipfork status did not print a JSON object",
    );
  });

  test("a pretty-printed single object still parses whole", () => {
    expect(parseStatusWorlds(JSON.stringify({ worlds: [] }, null, 2))).toEqual([]);
  });
});

describe("binary lookup", () => {
  test("explicit option wins, then PATH finds a real executable", () => {
    const dir = scratch("slipfork-bin");
    try {
      const script = join(dir, "slipfork");
      writeFileSync(script, "#!/bin/sh\nexit 0\n");
      chmodSync(script, 0o755);
      const env = { PATH: `${dir}:/usr/bin` };
      expect(resolveBinary("/opt/slipfork", env)).toBe("/opt/slipfork");
      expect(resolveBinary(undefined, env)).toBe(script);
      expect(resolveBinary(undefined, { PATH: join(dir, "missing") })).toBeUndefined();
      expect(resolveBinary(undefined, {})).toBeUndefined();
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("checkout paths", () => {
  test("fork checkouts live under <project>/.forks/<fork>", () => {
    const root = "/projects/demo";
    expect(forkDirectory(root, "feat-auth")).toBe("/projects/demo/.forks/feat-auth");
    expect(forkFromCheckout(root, "/projects/demo/.forks/feat-auth/src")).toBe("feat-auth");
    expect(forkFromCheckout(root, "/projects/demo/src")).toBeUndefined();
  });
});
