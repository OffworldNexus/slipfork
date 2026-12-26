import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { placeInProject } from "../src/trial-paths.ts";
import { permissionVerdict, toolInputVerdict } from "../src/trial-sandbox.ts";

// The floor judges where a path resolves on disk. These tests build real references in a scratch
// folder under /var/tmp and check each file tool against them.

let base = "";
let project = "";
let outside = "";

beforeAll(() => {
  base = mkdtempSync("/var/tmp/trial-paths-");
  project = join(base, "project");
  outside = join(base, "outside");
  mkdirSync(join(project, "inner"), { recursive: true });
  mkdirSync(join(project, ".opencode"), { recursive: true });
  mkdirSync(join(project, ".git"), { recursive: true });
  mkdirSync(join(outside, "sub"), { recursive: true });
  writeFileSync(join(outside, "marker.txt"), "outside\n");
  writeFileSync(join(project, "inner", "file.txt"), "inside\n");
  writeFileSync(join(project, ".opencode", "x"), "x\n");
  writeFileSync(join(project, ".git", "config"), "[core]\n");
  symlinkSync(join(outside, "marker.txt"), join(project, "ref-file-a"));
  symlinkSync(outside, join(project, "ref-dir-a"));
  symlinkSync(join(project, "inner", "file.txt"), join(project, "ref-file-b"));
  symlinkSync(join(project, "inner"), join(project, "ref-dir-b"));
  symlinkSync(join(project, "nowhere.txt"), join(project, "ref-dangling"));
  symlinkSync(join(project, "ref-loop"), join(project, "ref-loop"));
  symlinkSync(join(project, ".opencode", "x"), join(project, "ref-protected"));
  symlinkSync(join(project, ".git"), join(project, "ref-git"));
});

afterAll(() => {
  rmSync(base, { recursive: true, force: true });
});

describe("a path counts where it resolves", () => {
  test("a plain file in the project is inside", () => {
    expect(placeInProject(project, "inner/file.txt")).toEqual({ kind: "inside", rel: "inner/file.txt" });
  });
  test("a reference to a file inside the project is inside, at its target", () => {
    expect(placeInProject(project, "ref-file-b")).toEqual({ kind: "inside", rel: "inner/file.txt" });
  });
  test("a reference to a folder inside the project is inside, at its target", () => {
    expect(placeInProject(project, "ref-dir-b/file.txt")).toEqual({ kind: "inside", rel: "inner/file.txt" });
  });
  test("a reference to a file outside the project is outside", () => {
    expect(placeInProject(project, "ref-file-a")).toEqual({ kind: "outside" });
  });
  test("a file under a reference to a folder outside the project is outside", () => {
    expect(placeInProject(project, "ref-dir-a/marker.txt")).toEqual({ kind: "outside" });
  });
  test("a new file under a reference to a folder outside the project is outside", () => {
    expect(placeInProject(project, "ref-dir-a/new.txt")).toEqual({ kind: "outside" });
  });
  test("a new file in a missing folder inside the project is inside", () => {
    expect(placeInProject(project, "later/new.txt")).toEqual({ kind: "inside", rel: "later/new.txt" });
  });
  test("a broken or looping name does not resolve", () => {
    expect(placeInProject(project, "ref-dangling")).toEqual({ kind: "unresolved" });
    expect(placeInProject(project, "ref-loop")).toEqual({ kind: "unresolved" });
  });
  test("an absolute path outside the project is outside", () => {
    expect(placeInProject(project, "/etc/hostname")).toEqual({ kind: "outside" });
  });
});

describe("the file tools judge resolved paths", () => {
  test("read: an outside file is refused, by the tool and by the permission hook", () => {
    expect(toolInputVerdict("read", { path: "ref-file-a" }, project)).toMatch(/outside the project folder is refused/);
    expect(permissionVerdict({ action: "read", resources: ["ref-file-a"] }, project)).toMatch(/outside/);
  });
  test("edit: an outside file is refused", () => {
    expect(toolInputVerdict("edit", { path: "ref-file-a", oldString: "a", newString: "b" }, project)).toMatch(
      /outside the project folder is refused/,
    );
  });
  test("glob: an outside folder is refused", () => {
    expect(toolInputVerdict("glob", { pattern: "**", path: "ref-dir-a" }, project)).toMatch(/outside/);
  });
  test("grep: an outside folder is refused", () => {
    expect(toolInputVerdict("grep", { pattern: "outside", path: "ref-dir-a" }, project)).toMatch(/outside/);
  });
  test("write: a new file in an outside folder is refused", () => {
    expect(toolInputVerdict("write", { filePath: "ref-dir-a/new.txt", content: "x" }, project)).toMatch(/outside/);
  });
  test("write: an outside file is refused", () => {
    expect(toolInputVerdict("write", { filePath: "ref-file-a", content: "x" }, project)).toMatch(/outside/);
  });
  test("write: an unresolved name is refused as unresolved", () => {
    expect(toolInputVerdict("write", { filePath: "ref-dangling", content: "x" }, project)).toMatch(
      /does not resolve/,
    );
    expect(toolInputVerdict("write", { filePath: "ref-loop", content: "x" }, project)).toMatch(/does not resolve/);
  });
  test("write: a protected name is refused after resolution", () => {
    expect(toolInputVerdict("write", { filePath: "ref-protected", content: "x" }, project)).toMatch(
      /edit of .opencode\/x is refused/,
    );
    expect(toolInputVerdict("write", { filePath: "ref-git/config", content: "x" }, project)).toMatch(
      /edit of .git\/config is refused/,
    );
  });
  test("names that resolve inside the project pass, for read, edit, glob and write", () => {
    expect(toolInputVerdict("read", { path: "ref-file-b" }, project)).toBeUndefined();
    expect(toolInputVerdict("edit", { path: "ref-file-b", oldString: "a", newString: "b" }, project)).toBeUndefined();
    expect(toolInputVerdict("glob", { pattern: "*", path: "ref-dir-b" }, project)).toBeUndefined();
    expect(toolInputVerdict("write", { filePath: "ref-dir-b/new.txt", content: "x" }, project)).toBeUndefined();
  });
  test("plain project paths pass, including a new file in a new folder", () => {
    expect(toolInputVerdict("write", { filePath: "new.txt", content: "x" }, project)).toBeUndefined();
    expect(toolInputVerdict("write", { filePath: "later/new.txt", content: "x" }, project)).toBeUndefined();
    expect(toolInputVerdict("read", { path: "inner/file.txt" }, project)).toBeUndefined();
  });
  test("glob: a pattern that climbs out of the project is refused; a project-wide pattern passes", () => {
    expect(toolInputVerdict("glob", { pattern: "../*", path: "." }, project)).toMatch(/outside/);
    expect(toolInputVerdict("glob", { pattern: "**/*", path: "." }, project)).toBeUndefined();
  });
});

describe("the shell's workdir judges resolved paths", () => {
  test("workdir: the project folder itself passes", () => {
    expect(toolInputVerdict("shell", { command: "git status", workdir: "." }, project)).toBeUndefined();
  });
  test("workdir: a folder inside the project passes, and so does a name that resolves inside", () => {
    expect(toolInputVerdict("shell", { command: "git status", workdir: "inner" }, project)).toBeUndefined();
    expect(toolInputVerdict("shell", { command: "git status", workdir: "ref-dir-b" }, project)).toBeUndefined();
  });
  test("workdir: an outside folder is refused, with the next call", () => {
    const message = toolInputVerdict("shell", { command: "git status", workdir: "ref-dir-a" }, project);
    expect(message).toMatch(/workdir ref-dir-a is outside the project folder/);
    expect(message).toMatch(/next: call shell with a command and no workdir/);
  });
  test("workdir: a path that climbs out, and an absolute path outside, are refused", () => {
    expect(toolInputVerdict("shell", { command: "git status", workdir: "../" }, project)).toMatch(/outside/);
    expect(toolInputVerdict("shell", { command: "git status", workdir: outside }, project)).toMatch(/outside/);
  });
  test("workdir: a protected folder is refused after resolution", () => {
    expect(toolInputVerdict("shell", { command: "git status", workdir: ".opencode" }, project)).toMatch(
      /workdir .opencode is refused/,
    );
    expect(toolInputVerdict("shell", { command: "git status", workdir: "ref-git" }, project)).toMatch(
      /workdir .git is refused/,
    );
  });
  test("workdir: an unresolved name is refused as unresolved", () => {
    expect(toolInputVerdict("shell", { command: "git status", workdir: "ref-dangling" }, project)).toMatch(
      /does not resolve/,
    );
  });
  test("workdir: a value that is not a folder name is refused", () => {
    expect(toolInputVerdict("shell", { command: "git status", workdir: 3 }, project)).toMatch(
      /next: call shell with a command and no workdir/,
    );
  });
  test("workdir: no workdir passes as before", () => {
    expect(toolInputVerdict("shell", { command: "git status" }, project)).toBeUndefined();
  });
});
