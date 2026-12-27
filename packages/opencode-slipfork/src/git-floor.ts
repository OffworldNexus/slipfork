/**
 * The git floor: the shell's one git command, checked on the words the program receives.
 *
 * Quotes are removed first (`shell-words.ts`), so a quoted option or path is judged like a bare one.
 * Each subcommand takes only the options listed for it, spelled exactly. Every other word that starts
 * with `-` is refused, so a shortened, attached or clustered option is refused as well. A `gh`
 * command is handed to `gh-floor.ts`.
 */
import { ghVerdict } from "./gh-floor.ts";
import { PROTECTED_EDIT, placeInProject } from "./paths.ts";
import { splitShellWords, type ShellWord } from "./shell-words.ts";

/** Each git subcommand the shell accepts, with the only options it takes (exact spelling). */
const ACCEPTED_OPTIONS: ReadonlyMap<string, ReadonlySet<string>> = new Map<string, ReadonlySet<string>>([
  ["status", new Set(["--short", "-s", "--branch", "-b", "--porcelain"])],
  [
    "diff",
    new Set([
      "--cached",
      "--staged",
      "--stat",
      "--shortstat",
      "--numstat",
      "--name-only",
      "--name-status",
      "--no-color",
      "-p",
      "--patch",
    ]),
  ],
  [
    "log",
    new Set([
      "--oneline",
      "--graph",
      "--decorate",
      "--no-decorate",
      "--stat",
      "--name-only",
      "--name-status",
      "--no-color",
      "--all",
      "--reverse",
      "-p",
      "--patch",
    ]),
  ],
  ["show", new Set(["--oneline", "--stat", "--name-only", "--name-status", "--no-color", "--no-patch", "-s"])],
  ["rev-parse", new Set(["--show-toplevel", "--is-inside-work-tree", "--show-prefix", "--abbrev-ref"])],
  ["ls-files", new Set(["--cached", "--others", "--modified", "--deleted", "--exclude-standard"])],
  ["add", new Set<string>()],
  ["commit", new Set(["-m", "--message"])],
  ["switch", new Set(["-c"])],
  ["push", new Set(["-u", "--set-upstream"])],
]);
/** `git log -<n>`: the count limit only (`--max-count`), the one number form the list also takes. */
const LOG_COUNT = /^-[0-9]{1,6}$/;
/** A word the shell would expand or git would read as a pattern, outside a commit message. */
const UNSAFE_WORD = /[~$`\\*?[\]{}]/;
const SHELL_NEXT =
  'next: use slipfork_exec for commands in the world, or one plain git form: git status | git diff | git log | git add -- <paths> | git commit -m "<message>" | git switch -c <branch> | git push origin <branch>';

/** One refusal line: the reason, then the next call to make. */
export function refuseShell(reason: string): string {
  return `shell refused: ${reason}. ${SHELL_NEXT}`;
}

/** An option word the subcommand does not take, named with the options it does take. */
function refuseOption(sub: string, word: string, accepted: ReadonlySet<string>): string {
  const takes = accepted.size === 0 ? "no options" : `only ${[...accepted].join(", ")}`;
  return refuseShell(`${word} is refused for git ${sub}: not an accepted option; git ${sub} takes ${takes}`);
}

/** The indexes of the words that are a commit message: the word after -m or --message. */
function messageWords(sub: string, args: readonly ShellWord[]): ReadonlySet<number> {
  const found = new Set<number>();
  if (sub !== "commit") return found;
  args.forEach((word, index) => {
    if ((word.text === "-m" || word.text === "--message") && index + 1 < args.length) found.add(index + 1);
  });
  return found;
}

/** Why one path argument is refused, or undefined when it names a place inside the project. */
function pathRefusal(verb: string, text: string, projectRoot: string, protectedToo: boolean): string | undefined {
  if (text.startsWith(":")) return refuseShell(`${verb} ${text} is refused: pathspec magic is not allowed`);
  const placed = placeInProject(projectRoot, text);
  if (placed.kind !== "inside") return refuseShell(`${verb} ${text} is refused: paths stay inside the project folder`);
  if (protectedToo && PROTECTED_EDIT.test(placed.rel)) {
    return refuseShell(
      `${verb} ${placed.rel} is refused: paths stay inside the project and outside .git and .opencode`,
    );
  }
  return undefined;
}

/** The non-option words that name paths: every word after `--`, and every other word not skipped. */
function pathsRefusal(
  args: readonly ShellWord[],
  skip: ReadonlySet<number>,
  verb: string,
  projectRoot: string,
  protectedToo: boolean,
): string | undefined {
  let afterEnd = false;
  for (const [index, word] of args.entries()) {
    if (skip.has(index)) continue;
    if (word.text === "--") {
      afterEnd = true;
      continue;
    }
    if (!afterEnd && word.text.startsWith("-")) continue;
    const refusal = pathRefusal(verb, word.text, projectRoot, protectedToo);
    if (refusal !== undefined) return refusal;
  }
  return undefined;
}

function pushRefusal(args: readonly ShellWord[]): string | undefined {
  const names = args.filter((word) => !word.text.startsWith("-")).map((word) => word.text);
  if (names[0] !== "origin") return refuseShell("push only to origin by name: git push origin <branch>");
  const badRef = names
    .slice(1)
    .find(
      (ref) =>
        ref.startsWith("+") || ref.startsWith("/") || ref.startsWith(".") || ref.startsWith(":") || ref.includes("://"),
    );
  if (badRef !== undefined) return refuseShell(`${badRef} is not a branch name at origin`);
  return undefined;
}

/** Why one shell command is refused, or undefined when it is one accepted command. */
export function shellVerdict(command: string, projectRoot: string): string | undefined {
  const text = command.trim();
  if (text.length === 0) return refuseShell("the command is empty");
  const split = splitShellWords(text);
  if ("refused" in split) return refuseShell(`one plain git command only: ${split.refused}`);
  const [head, sub, ...args] = split.words;
  if (head === undefined) return refuseShell("the command is empty");
  if (head.text === "gh" && head.unquotedHazard === undefined) return ghVerdict(split.words);
  if (head.text !== "git" || head.unquotedHazard !== undefined) {
    if (/^[A-Za-z_][A-Za-z0-9_]*=/.test(head.text)) return refuseShell("no environment assignment before git");
    return refuseShell(`only git runs in this shell, not ${head.text}`);
  }
  if (sub === undefined) return refuseShell("git needs a subcommand");
  if (sub.text.startsWith("-")) return refuseShell(`git options before the subcommand (${sub.text}) are refused`);
  const accepted = ACCEPTED_OPTIONS.get(sub.text);
  if (accepted === undefined) return refuseShell(`git ${sub.text} is not in the sandbox's list`);
  const message = messageWords(sub.text, args);
  let endOfOptions = false;
  for (const [index, word] of args.entries()) {
    if (message.has(index)) {
      if (word.unquotedHazard !== undefined) {
        return refuseShell(`${word.unquotedHazard} outside quotes is refused in a commit message`);
      }
      continue;
    }
    if (!endOfOptions && word.text === "--") {
      endOfOptions = true;
      continue;
    }
    if (!endOfOptions && word.text.startsWith("-")) {
      const countForm = sub.text === "log" && LOG_COUNT.test(word.text);
      if (!accepted.has(word.text) && !countForm) return refuseOption(sub.text, word.text, accepted);
      continue;
    }
    if (UNSAFE_WORD.test(word.text)) {
      return refuseShell(`${word.text} is refused: no ~, $, backtick, backslash or glob characters`);
    }
  }
  switch (sub.text) {
    case "commit":
      if (message.size === 0) return refuseShell("commit needs -m <message>, or an editor would open");
      return pathsRefusal(args, message, "staging", projectRoot, true);
    case "push":
      return pushRefusal(args);
    case "add":
      return pathsRefusal(args, new Set(), "staging", projectRoot, true);
    case "switch":
      return undefined;
    default:
      return pathsRefusal(args, new Set(), "reading", projectRoot, false);
  }
}
