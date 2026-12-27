/**
 * The `gh` forms the sandbox floor accepts: `gh pr create`, `gh pr view` and `gh pr checks`.
 *
 * Judged on the parsed words (`shell-words.ts`), never on the text. A repository selector (`-R`,
 * `--repo`), an option that reads a file (`-F`, `--body-file`, `-T`, `--template`), a URL, and an
 * owner/repo argument are refused, and every other `gh` command is refused. The permission profile
 * decides separately whether `gh` runs at all.
 */
import type { ShellWord } from "./shell-words.ts";

const GH_NEXT =
  'next: use one of gh pr create --title "<title>" --body "<text>", gh pr view [<number>] or gh pr checks [<number>]';
const REPO_OPTIONS: ReadonlySet<string> = new Set(["-R", "--repo"]);
const FILE_OPTIONS: ReadonlySet<string> = new Set(["-F", "--body-file", "-T", "--template"]);
const CREATE_VALUE_OPTIONS: ReadonlySet<string> = new Set([
  "--title",
  "-t",
  "--body",
  "-b",
  "--base",
  "-B",
  "--head",
  "-H",
]);
const CREATE_FLAGS: ReadonlySet<string> = new Set(["--draft", "-d"]);
const BRANCH_OPTIONS: ReadonlySet<string> = new Set(["--base", "-B", "--head", "-H"]);
const LONG_NAME: ReadonlyMap<string, string> = new Map([
  ["-t", "--title"],
  ["-b", "--body"],
  ["-B", "--base"],
  ["-H", "--head"],
  ["-d", "--draft"],
]);
const PR_NUMBER = /^[1-9][0-9]{0,8}$/;

function refuseGh(reason: string): string {
  return `shell refused: ${reason}. ${GH_NEXT}`;
}

/** Why one `gh` command is refused, or undefined when it is an accepted form. `words[0]` is `gh`. */
export function ghVerdict(words: readonly ShellWord[]): string | undefined {
  for (const word of words) {
    if (word.unquotedHazard !== undefined) {
      return refuseGh(`${word.unquotedHazard} outside quotes is refused`);
    }
  }
  const [, group, action, ...args] = words;
  if (group === undefined) return refuseGh("gh needs a command");
  if (group.text.startsWith("-")) return refuseGh(`gh options before the command (${group.text}) are refused`);
  if (group.text !== "pr") return refuseGh(`gh ${group.text} is not in the sandbox's list`);
  const named = words
    .slice(1, 3)
    .map((word) => word.text)
    .join(" ");
  if (action?.text === "create") return createVerdict(args);
  if (action?.text === "view" || action?.text === "checks") return numberVerdict(args);
  return refuseGh(`gh ${named} is not in the sandbox's list`);
}

/** `gh pr create`: only the title, body, branch and draft options; a title and a body are required. */
function createVerdict(args: readonly ShellWord[]): string | undefined {
  const seen = new Set<string>();
  for (let index = 0; index < args.length; index += 1) {
    const word = args[index];
    if (word === undefined) continue;
    const equals = word.text.startsWith("--") ? word.text.indexOf("=") : -1;
    const name = equals > 0 ? word.text.slice(0, equals) : word.text;
    if (REPO_OPTIONS.has(name)) {
      return refuseGh(`${name} is refused: the sandbox works only in this project's repository`);
    }
    if (FILE_OPTIONS.has(name)) return refuseGh(`${name} is refused: an option that reads a file is not allowed`);
    if (CREATE_FLAGS.has(name)) {
      if (equals > 0) return refuseGh(`${name} takes no value`);
      seen.add(LONG_NAME.get(name) ?? name);
      continue;
    }
    if (!CREATE_VALUE_OPTIONS.has(name)) {
      return word.text.startsWith("-")
        ? refuseGh(`gh pr create ${name} is not in the sandbox's list`)
        : refuseGh(`gh pr create takes no argument ${word.text}`);
    }
    const value = equals > 0 ? word.text.slice(equals + 1) : args[index + 1]?.text;
    if (equals < 0) index += 1;
    if (value === undefined) return refuseGh(`${name} needs a value`);
    if (BRANCH_OPTIONS.has(name) && value.includes(":")) {
      return refuseGh(`${name} ${value} names another repository: use a branch name`);
    }
    seen.add(LONG_NAME.get(name) ?? name);
  }
  for (const required of ["--title", "--body"]) {
    if (!seen.has(required)) return refuseGh(`gh pr create needs ${required}`);
  }
  return undefined;
}

/** `gh pr view` and `gh pr checks`: at most one pull request number and no options. */
function numberVerdict(args: readonly ShellWord[]): string | undefined {
  for (const word of args) {
    if (REPO_OPTIONS.has(word.text)) {
      return refuseGh(`${word.text} is refused: the sandbox works only in this project's repository`);
    }
    if (word.text.startsWith("-")) return refuseGh(`${word.text} is refused: this form takes no options`);
  }
  if (args.length > 1) return refuseGh("this form takes one pull request number");
  const [only] = args;
  if (only !== undefined && !PR_NUMBER.test(only.text)) {
    return refuseGh(`a pull request is named by its number, not ${only.text}`);
  }
  return undefined;
}
