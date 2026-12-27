/**
 * The words one shell command gives its program.
 *
 * Quotes are removed the way the shell removes them, and every check then runs on those words. A
 * command the sandbox cannot read faithfully is refused here: unbalanced quotes, a backslash outside
 * quotes, a `$` or a backtick anywhere but inside single quotes, and any character that chains,
 * redirects or groups commands outside quotes. Inside double quotes a backslash escapes only `"`,
 * `\`, `$` and a backtick, as the shell does. A word records the first unquoted character the
 * shell would expand (`~`, a glob or a brace), if any.
 */
export interface ShellWord {
  /** The word as the program receives it: quotes removed. */
  readonly text: string;
  /** The first unquoted character the shell would expand (`~`, a glob or a brace), if any. */
  readonly unquotedHazard: string | undefined;
}

export type SplitShell = { readonly words: readonly ShellWord[] } | { readonly refused: string };

const CHAINING = ";|&<>()#";
const EXPANDING = "~*?[]{}";
const ESCAPABLE_IN_DOUBLE_QUOTES = '"\\$`';

/** Splits one command into words, or says why it cannot be read faithfully. */
export function splitShellWords(command: string): SplitShell {
  if (/[\r\n]/.test(command)) return { refused: "a line break is refused" };
  const chars = [...command];
  const words: ShellWord[] = [];
  let text = "";
  let hazard: string | undefined;
  let open = false;
  let quote: "'" | '"' | undefined;
  const close = (): void => {
    if (open) words.push({ text, unquotedHazard: hazard });
    text = "";
    hazard = undefined;
    open = false;
  };
  for (let i = 0; i < chars.length; i++) {
    const ch = chars[i] ?? "";
    const next = chars[i + 1] ?? "";
    if (quote === "'") {
      if (ch === "'") quote = undefined;
      else text += ch;
      continue;
    }
    if (quote === '"') {
      if (ch === '"') {
        quote = undefined;
        continue;
      }
      if (ch === "$" || ch === "`") return { refused: `${ch} inside double quotes is refused` };
      if (ch === "\\" && next !== "" && ESCAPABLE_IN_DOUBLE_QUOTES.includes(next)) {
        text += next;
        i++;
        continue;
      }
      text += ch;
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      open = true;
      continue;
    }
    if (/\s/.test(ch)) {
      close();
      continue;
    }
    if (ch === "$" || ch === "`" || ch === "\\") return { refused: `${ch} outside quotes is refused` };
    if (CHAINING.includes(ch)) return { refused: "a chaining, redirect or grouping character is outside quotes" };
    if (EXPANDING.includes(ch)) hazard ??= ch;
    text += ch;
    open = true;
  }
  if (quote !== undefined) return { refused: "unbalanced quotes" };
  close();
  return { words };
}
