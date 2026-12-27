import { describe, expect, test } from "bun:test";

import { shellVerdict } from "../src/git-floor.ts";

// `gh` in the shell floor: the three forms, judged on the parsed words. The floor passes an accepted
// form; the permission profile decides whether gh runs at all (it denies every gh command).

const ROOT = "/var/tmp/gh-floor";

describe("gh accepts the three forms on parsed words", () => {
  for (const command of [
    'gh pr create --title "add the endpoint" --body "adds GET /notes"',
    'gh pr create --title=x --body=y --base main --head trial/361 --draft',
    'gh pr create -t x -b "" -B main -H feature',
    'gh pr create --title "two words" --body "a ~ b"',
    "gh pr view",
    "gh pr view 12",
    "gh pr checks 12",
  ]) {
    test(command, () => expect(shellVerdict(command, ROOT)).toBeUndefined());
  }
});

describe("gh refuses everything else, and names the forms that are allowed", () => {
  const refused: readonly [string, RegExp][] = [
    ["gh -R owner/repo pr view 1", /options before the command \(-R\)/],
    ["gh pr create --repo owner/repo --title x --body y", /works only in this project/],
    ["gh pr create -R owner/repo --title x --body y", /works only in this project/],
    ["gh pr view 1 -R owner/repo", /works only in this project/],
    ["gh pr create --title x --body y --body-file /etc/hostname", /reads a file/],
    ["gh pr create -F body.md --title x --body y", /reads a file/],
    ["gh pr create --title x --body y --template t.md", /reads a file/],
    ["gh pr create --title x", /needs --body/],
    ["gh pr create --body y", /needs --title/],
    ["gh pr create --title x --body y --base owner:main", /names another repository/],
    ["gh pr create --title x --body y --head other:feature", /names another repository/],
    ["gh pr create --title x --body y extra", /takes no argument extra/],
    ["gh pr create --title x --body y --web", /gh pr create --web is not in the sandbox's list/],
    ["gh pr view https://github.com/owner/repo/pull/1", /named by its number/],
    ["gh pr view owner/repo/1", /named by its number/],
    ["gh pr view owner/repo#1", /one plain git command only/],
    ["gh pr view 1 --json title", /takes no options/],
    ["gh pr view 1 2", /one pull request number/],
    ["gh pr merge 1", /gh pr merge is not in the sandbox's list/],
    ["gh api repos/owner/repo", /gh api is not in the sandbox's list/],
    ["gh alias list", /gh alias is not in the sandbox's list/],
    ["gh", /gh needs a command/],
    ['gh pr create --title "$HOME" --body y', /inside double quotes is refused/],
    ["gh pr create --title x --body ~/notes.md", /~ outside quotes is refused/],
    ["gh pr view 1; touch marker", /one plain git command only/],
    ['gh pr create --title x --body "unclosed', /unbalanced quotes/],
  ];
  for (const [command, pattern] of refused) {
    test(command, () => {
      const message = shellVerdict(command, ROOT);
      expect(message).toMatch(pattern);
      expect(message).toContain("next: ");
    });
  }

  test("a refused gh form names the forms to use", () => {
    expect(shellVerdict("gh pr merge 1", ROOT)).toContain("next: use one of gh pr create");
  });
});
