/**
 * The sandbox floor: the checks the plugin makes itself in its permission and execute hooks, whatever
 * the profile's rules say.
 *
 * A file tool's paths are judged where they resolve on disk (`paths.ts`). The shell's command goes
 * to the git floor, and its `workdir` is judged as a path. A call with no rule here gets no verdict
 * from this module.
 */
import { shellVerdict } from "./git-floor.ts";
import { PROTECTED_EDIT, placeInProject } from "./paths.ts";
import { SANDBOX_TOOL_NAMES } from "./sandbox-tools.ts";

/** The actions a sandboxed session may use at all; any other action is refused before the profile. */
const SANDBOX_ACTIONS: ReadonlySet<string> = new Set(["read", "glob", "grep", "edit", "write", "shell"]);
/** `write` is the edit action: the same denies apply to both. */
const EDIT_ACTIONS: ReadonlySet<string> = new Set(["edit", "write"]);
/** The action each file tool is judged as. */
const FILE_TOOL_ACTION: ReadonlyMap<string, string> = new Map([
  ["read", "read"],
  ["glob", "glob"],
  ["grep", "grep"],
  ["edit", "edit"],
  ["write", "edit"],
]);

/** The refusal for a tool or action the sandbox does not offer, with the call to make instead. */
export function notAvailable(tool: string): string {
  return `${tool} is not available in a sandboxed session. next: use slipfork_exec for commands in the world, or read and edit files in the project`;
}

/** Why a permission request is refused, or undefined when the profile decides. */
export function permissionVerdict(
  input: { readonly action: string; readonly resources: readonly string[] },
  projectRoot: string,
): string | undefined {
  if ((SANDBOX_TOOL_NAMES as readonly string[]).includes(input.action)) return undefined;
  if (!SANDBOX_ACTIONS.has(input.action)) return notAvailable(input.action);
  if (input.action === "shell") {
    if (input.resources.length === 0) return shellVerdict("", projectRoot);
    for (const command of input.resources) {
      const message = shellVerdict(command, projectRoot);
      if (message !== undefined) return message;
    }
    return undefined;
  }
  for (const resource of input.resources) {
    const placed = placeInProject(projectRoot, resource);
    if (placed.kind === "unresolved") {
      return `${input.action} of a path that does not resolve is refused. next: use a file inside the project folder`;
    }
    if (placed.kind === "outside") {
      return `${input.action} outside the project folder is refused. next: use a path inside the project folder`;
    }
    if (EDIT_ACTIONS.has(input.action) && PROTECTED_EDIT.test(placed.rel)) {
      return `edit of ${placed.rel} is refused. next: edit project files outside .git and .opencode`;
    }
  }
  return undefined;
}

/** The path arguments one file-tool call names. A glob pattern counts too. */
function pathArguments(tool: string, record: Record<string, unknown>): string[] {
  const targets = [record.filePath, record.file_path, record.path].filter(
    (value): value is string => typeof value === "string",
  );
  if (tool === "glob" && typeof record.pattern === "string") targets.push(record.pattern);
  return targets;
}

/** The shell's `workdir`: it must resolve to the project folder or a folder inside it. */
function workdirVerdict(workdir: unknown, projectRoot: string): string | undefined {
  if (workdir === undefined) return undefined;
  const refuse = (reason: string): string =>
    `shell refused: ${reason}. next: call shell with a command and no workdir, or with a workdir inside the project folder`;
  if (typeof workdir !== "string") return refuse("workdir must be a folder name");
  const placed = placeInProject(projectRoot, workdir);
  if (placed.kind === "unresolved") return refuse(`workdir ${workdir} does not resolve`);
  if (placed.kind === "outside") return refuse(`workdir ${workdir} is outside the project folder`);
  if (PROTECTED_EDIT.test(placed.rel)) return refuse(`workdir ${placed.rel} is refused: paths stay outside .git and .opencode`);
  return undefined;
}

/** The floor for one tool call's input: the shell command and its workdir, or every path a file tool names. */
export function toolInputVerdict(tool: string, input: unknown, projectRoot: string): string | undefined {
  const record = typeof input === "object" && input !== null ? (input as Record<string, unknown>) : {};
  if (tool === "shell") {
    const command = typeof record.command === "string" ? record.command : "";
    return shellVerdict(command, projectRoot) ?? workdirVerdict(record.workdir, projectRoot);
  }
  const action = FILE_TOOL_ACTION.get(tool);
  if (action === undefined) return undefined;
  const targets = pathArguments(tool, record);
  if (tool === "write" && targets.length === 0) {
    return 'write refused: no file path. next: call write with {"filePath": "<file inside the project>", "content": "<text>"}';
  }
  for (const target of targets) {
    const message = permissionVerdict({ action, resources: [target] }, projectRoot);
    if (message !== undefined) return message;
  }
  return undefined;
}
