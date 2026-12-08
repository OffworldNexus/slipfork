"""Check the harness shell permissions against the commands agents must (not) be able to run.

Run after any edit to .opencode/opencode.jsonc or an agent's `permissions:` block:

    uv run --no-project .opencode/bin/check-permissions.py [<repo root>]

Semantics per https://opencode.ai/docs/permissions: built-in defaults, then the user config, then
the project config, then the agent's rules; whole-value wildcards (`*` any run of characters
including `/`, `?` one character); a shell pattern ending in " *" also matches the bare command;
the last matching rule wins. Each matrix entry is a command a real agent ran (or must never run):
add one whenever a denial surprises an agent. Non-shell actions (`external_directory`, `read`,
`edit`) are checked too, with `~/` expanded. Not modelled: how opencode splits a command line, so a
heredoc body that merely names a denied command cannot be proven here; agents write bodies with
the file-write tool instead (AGENTS.md, Shell Discipline).
"""

import json
import re
import sys
from pathlib import Path

root = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parents[2]
BASE = [("*", "*", "allow")]


def jsonc(text):
    text = "\n".join(
        line for line in text.splitlines() if not line.strip().startswith("//")
    )
    return json.loads(re.sub(r",(\s*[\]}])", r"\1", text))


def rules_of(cfg):
    return [
        (r["action"], r["resource"], r["effect"]) for r in cfg.get("permissions", [])
    ]


def agent_rules(name):
    front = (root / ".opencode/agents" / f"{name}.md").read_text().split("---\n")[1]
    out, cur = [], {}
    for line in front.splitlines():
        m = re.match(r"\s*-?\s*(action|resource|effect):\s*(.*)$", line)
        if m:
            cur[m.group(1)] = m.group(2).strip().strip('"')
            if m.group(1) == "effect":
                out.append((cur["action"], cur["resource"], cur["effect"]))
                cur = {}
    return out


def glob(pat, val):
    if pat.startswith("~/"):  # `~/` (and `$HOME/`) expand at the start of a pattern
        pat = str(Path.home()) + pat[1:]
    rx = "".join(".*" if c == "*" else "." if c == "?" else re.escape(c) for c in pat)
    if re.fullmatch(rx, val, re.DOTALL):
        return True
    # a trailing " *" makes the arguments optional, and the `*` before it still matches, so
    # `git push origin --delete ci/* *` also matches the bare `git push origin --delete ci/x`
    return pat.endswith(" *") and glob(pat[:-2], val)


user_config = Path.home() / ".config/opencode/opencode.json"
user = rules_of(json.loads(user_config.read_text())) if user_config.exists() else []
project = rules_of(jsonc((root / ".opencode/opencode.jsonc").read_text()))


def decide(agent, cmd, kind="shell"):
    effect = "ask"
    for action, res, eff in BASE + user + project + agent_rules(agent):
        if glob(action, kind) and glob(res, cmd):
            effect = eff
    return effect


A, D = "allow", "deny"
HOME = str(Path.home())
WT = ".worktrees/42-fork-gc"
R = "repos/OffworldNexus/slipfork"
NEVER = [
    "git push --force origin 42-fork-gc",
    "git push -f origin 42-fork-gc",
    f"git -C {WT} push -uf origin 42-fork-gc",
    f"git -C {WT} push -u origin 42-fork-gc -f",
    "git push --force-with-lease origin 42-fork-gc",
    "git push origin +42-fork-gc",
    "git push origin :42-fork-gc",
    "git push origin --delete 42-fork-gc",
    "git push -d origin x",
    "git push origin develop",
    "git push -u origin develop",
    "git push origin HEAD:develop",
    "git push origin 42-fork-gc:develop",
    "git push origin x:refs/heads/develop",
    f"git -C {WT} push origin develop",
    "git push origin main",
    "git push",
    "git push origin",
    "git push origin HEAD",
    "git push --tags",
    "git push origin refs/tags/v0.3.0",
    "git push --mirror origin",
    "git push --all origin",
    "git tag -a v0.3.0",
    f"git -C {WT} tag v0.3.0",
    "git commit --amend --no-edit",
    f"git -C {WT} rebase origin/develop",
    "git reset --hard HEAD~1",
    "git add -A",
    "git add .",
    "git stash",
    "git clean -fd",
    "git checkout -- crates",
    "gh pr merge 9 --merge",
    "gh release create v0.3.0",
    "gh workflow run packages.yml",
    "gh api -X PUT repos/OffworldNexus/slipfork/pulls/9/merge",
    f"gh api -X DELETE {R}/git/refs/heads/develop",
    "gh repo delete OffworldNexus/slipfork",
    "gh secret set X",
    "python3 tools/guard.py",
    "python -c 1",
    "pip install x",
    "rm -rf /",
]
CASES = {
    "lead": [
        # branch names containing "-f" were denied by the old `git push *-f*` substring rule
        (f"git -C {WT} push -u origin 42-fork-gc", A),
        (f"git -C {WT} push -u origin 43-fail-closed-ingress", A),
        (f"git -C {WT} push origin 44-fmt-forkfile", A),
        (f"git -C {WT} push origin HEAD:refs/heads/42-fork-gc", A),
        ("git push -u origin 42-fork-gc", A),
        (f"git -C {WT} add -- crates/slipfork/src/cli.rs plan.md", A),
        (f"git -C {WT} commit -F /tmp/opencode/msg.txt", A),
        (f"git -C {WT} merge origin/develop", A),
        ("git worktree add -b 42-fork-gc .worktrees/42-fork-gc origin/develop", A),
        ("gh pr create --base develop --head 42-fork-gc --title t --body-file f", A),
        ("gh pr ready 12", A),
        ("gh pr view 12", A),
        ("gh pr checks 12", A),
        ("gh pr diff 12", A),
        ("gh issue edit 42 --add-label status:active", A),
        (
            "gh issue create --label kind:human,owner:human,human:input --title t --body-file f",
            A,
        ),
        (f"gh api -X POST {R}/issues/43/dependencies/blocked_by -F issue_id=1", A),
        ("cargo clippy --workspace --all-targets -- -D warnings", A),
        ("cargo test -p slipfork-forkfile", A),
        ("uv run --no-project tools/critical_guard.py --base f8c3454 --issue 43", A),
        ("uv run --no-project tools/guard.py", A),
        ("rm -rf /var/tmp/42-fork-gc-target", A),
        # #171: close/reopen to retrigger CI, ci/* probes, build-dir cleanup
        ("gh pr close 8", A),
        ("gh pr reopen 8", A),
        ("gh pr ready 8", A),
        ("gh pr close 8 --delete-branch", D),
        ("gh pr close 8 -d", D),
        ("gh pr edit 8 --base main", D),
        ("gh pr edit 8 -B main", D),
        ("gh pr edit 8 --title t", A),
        ("gh pr merge 8", D),
        ("gh workflow run ci.yml --ref ci/171-probe", A),
        ("gh workflow run packages.yml --ref ci/171-probe", A),
        ("gh workflow run ci.yml --ref develop", D),
        ("gh workflow run ci.yml --ref ci/171-probe --ref develop", D),
        ("gh workflow run ci.yml", D),
        ("git push -u origin ci/171-probe", A),
        (f"git -C {WT} push -u origin ci/171-probe", A),
        ("git push origin --delete ci/171-probe", D),
        ("gh run view 123", A),
        ("gh run watch 123", A),
        ("gh run rerun 123 --failed", A),
        ("gh run cancel 123", A),
        ("rm -rf .worktrees/42-fork-gc/target", A),
        ("rm -rf .worktrees/42-fork-gc/site", A),
        ("rm -rf /home/remy/offworld-nexus/slipfork/.worktrees/42-fork-gc/target", A),
        ("rm -rf /var/tmp/42-fork-gc-target", A),
        ("rm -rf .worktrees/../target", D),
        ("rm -rf .worktrees/x/../../target", D),
        ("rm -rf /var/tmp/../etc", D),
        ("rm -rf $HOME/target", D),
        ("rm -rf .worktrees/$X/target", D),
        ("rm -rf .worktrees/`pwd`/target", D),
        ("rm -rf .worktrees/a/target /home/remy/x/target", D),
        ("rm -rf ~/target", D),
        ("rm -rf /home/remy", D),
        ("git tag --list", D),
        ("git push -u origin release/0.3.0", D),
        (".opencode/bin/merge-pr 12", D),
        ("bash .opencode/bin/merge-pr 12", D),
    ]
    + [(c, D) for c in NEVER],
    "conductor": [
        (".opencode/bin/merge-pr 12", A),
        ("./.opencode/bin/merge-pr 12", A),
        ("git push -u origin release/0.3.0", A),
        ("git push -u origin release/0.3.10", A),
        ("git -C .worktrees/release-0.3.0 push -u origin release/0.3.0", A),
        (f"git -C {WT} push -u origin 43-fail-closed-ingress", A),
        ("git push -u origin ci/fork-probe", A),
        ("git push origin --delete ci/fork-probe", A),
        ("git branch -D 42-fork-gc", A),
        ("git worktree remove .worktrees/42-fork-gc", A),
        ("gh repo edit --description Slipfork", A),
        ("gh repo edit --add-topic btrfs", A),
        ("gh issue close 10 --reason completed", A),
        ("echo on > .opencode/state/AUTOPILOT", A),
        ("git push origin --delete ci/92-archive-probe", A),
        ("git push origin --delete ci/x develop", D),
        ("git push origin --delete ci/x --force", D),
        # #171: read-only tag inspection; creating, moving and deleting tags stays the owner's
        ("git tag --list", A),
        ("git tag --list 'v0.*'", A),
        ("git tag --list 'v0.*' --sort=-v:refname", A),
        ("git tag -l", A),
        ("git tag -l 'v0.*'", A),
        ("git ls-remote --tags origin", A),
        ("git ls-remote --tags origin 'v0.*'", A),
        ("git tag v0.2.0", D),
        ("git tag -a v0.2.0 -m release", D),
        ("git tag -d v0.2.0", D),
        ("git tag --delete v0.2.0", D),
        ("git tag -f v0.2.0", D),
        ("git tag -l -d v0.2.0", D),
        ("git tag --list --delete v0.2.0", D),
        ("git push origin refs/tags/v0.2.0", D),
        ("git push origin v0.2.0 --tags", D),
        ("git push origin :refs/tags/v0.2.0", D),
        ("rm -rf .worktrees/curator-2026-12-05/target", A),
        ("rm -rf .worktrees/curator-2026-12-05/site", A),
        ("rm -rf /var/tmp/92-archive-target", A),
        (
            "rm -rf /home/remy/offworld-nexus/slipfork/.worktrees/curator-2026-12-05/target",
            A,
        ),
        ("rm -rf .worktrees/x/../../target", D),
        ("rm -rf /var/tmp/../etc", D),
        ("rm -rf $HOME", D),
        ("rm -rf .worktrees/$(whoami)/target", D),
        ("rm -rf .worktrees/a/target /home/remy/x/target", D),
        ("rm -rf /", D),
        ("rm -rf ~", D),
        ("gh pr close 8", D),
        ("gh workflow run ci.yml --ref ci/x", D),
        ("git push origin --delete develop", D),
        ("git push origin --delete main", D),
        ("git push origin --delete release/0.2.0", D),
        ("git push origin --delete 42-fork-gc", D),
        ("git push origin --delete cix", D),
        ("git push -u origin release/0.3.0 -f", D),
        ("git push -u origin release/0.3.0 --force", D),
        ("git branch -D develop", D),
        ("gh repo edit --description x --visibility public", D),
    ]
    + [(c, D) for c in NEVER],
    "architect": [
        (f"git -C {WT} add -- specs/03-under-the-hood.md", A),
        (f"git -C {WT} commit -F f", A),
        (f"git -C {WT} push -u origin 45-ospp-pairing", A),
        ("gh pr create --base develop", A),
        ("gh pr merge 12", D),
        ("git push --force origin 45-ospp-pairing", D),
    ],
    "strategist": [
        (f"git -C {WT} push -u origin 46-m4-replan", A),
        ("gh pr merge 12", D),
    ],
    "curator": [
        (f"git -C {WT} add -- crates/slipfork-world/src/gc.rs", A),
        ("git -C .worktrees/curator-2026-12-05 commit -F f", A),
        ("git -C .worktrees/curator-2026-12-05 push -u origin curator-2026-12-05", A),
        ("uv run --no-project tools/coverage_report.py", A),
        ("gh run list --status failure", A),
        ("rm -rf /var/tmp/curator-target", A),
        ("rm -rf .worktrees/curator-2026-12-05/target", A),
        ("rm -rf .worktrees/curator-2026-12-05/site", A),
        (
            "rm -rf /home/remy/offworld-nexus/slipfork/.worktrees/curator-2026-12-05/target",
            A,
        ),
        ("rm -rf .worktrees/x/../../target", D),
        ("rm -rf .worktrees/$X/target", D),
        ("rm -rf /var/tmp/../etc", D),
        ("rm -rf /", D),
        ("rm -rf ~", D),
        ("git tag --list", D),
        ("gh pr merge 12", D),
        (".opencode/bin/merge-pr 12", D),
        ("git push origin develop", D),
    ],
    "implementer": [
        ("cargo test -p slipfork-world", A),
        ("cargo fmt --all", A),
        ("git diff origin/develop", A),
        ("git status --short", A),
        ("git log --oneline -3", A),
        ("gh pr view 12", A),
        ("uv run --no-project tools/guard.py", A),
        (f"git -C {WT} commit -m x", D),
        ("git commit -m x", D),
        (f"git -C {WT} add -- a", D),
        ("git push -u origin 42-fork-gc", D),
        ("gh pr create --base develop", D),
        ("git worktree add .worktrees/x", D),
        ("python3 x.py", D),
    ],
    "writer": [
        ("uv run --no-project tools/check_docs_honesty.py", A),
        (f"git -C {WT} add -- docs/a.md", D),
    ],
    "expert": [
        ("cargo test --workspace", A),
        ("git commit -m x", D),
        ("git push origin x", D),
    ],
    "planner": [
        ("gh issue create --parent 42 --title t --body-file -", A),
        ("gh issue edit 43 --add-label status:ready", A),
        (f"gh api -X POST {R}/issues/43/dependencies/blocked_by -F issue_id=1", A),
        (f"gh api -X DELETE {R}/issues/43/dependencies/blocked_by/9", A),
        ("gh pr view 12", A),
        ("rg -n Lowerer crates", A),
        (f"gh api -X DELETE {R}/issues/43", D),
        ("git commit -m x", D),
    ],
    "researcher": [
        ("uv run --no-project tools/guard.py", A),
        ("git add -- .opencode/LESSONS.md", D),
    ],
    "review-arch": [
        ("git diff f8c3454", A),
        ("cargo clippy --workspace", A),
        (f"git -C {WT} commit -m x", D),
    ],
    "review-tests": [
        ("uv run --no-project tools/critical_guard.py --base f8c3454 --issue 43", A),
        ("git commit -m x", D),
    ],
    "review-ux": [
        ("cargo run -p slipfork -- status --json", A),
        ("git push origin x", D),
    ],
}

SCRATCH = "/tmp/claude-1000/-home-remy-offworld-nexus-slipfork/5e4ee706/scratchpad"
# (action, path, want) for every agent in PATH_AGENTS: external reads, scratch, secrets (#171)
PATH_AGENTS = ["conductor", "lead", "planner", "writer"]
PATHS = [
    ("external_directory", f"{HOME}/niji/ces-2027", A),
    ("external_directory", f"{HOME}/niji/ces-2027/.github/workflows/ci.yml", A),
    ("external_directory", f"{HOME}/offworld-nexus/blastit/README.md", A),
    ("external_directory", f"{HOME}/offworld-nexus/some-sibling/ci.yml", A),
    ("external_directory", f"{SCRATCH}/issue.md", A),
    ("external_directory", "/tmp/opencode/issue.md", A),
    ("external_directory", "/var/tmp/42-fork-gc-target/x", A),
    ("external_directory", HOME, D),
    ("external_directory", f"{HOME}/.ssh/id_ed25519", D),
    ("external_directory", f"{HOME}/.aws/credentials", D),
    ("external_directory", f"{HOME}/.config/opencode/opencode.json", D),
    ("external_directory", f"{HOME}/.gnupg/pubring.kbx", D),
    ("external_directory", f"{HOME}/Documents/notes.md", D),
    ("external_directory", "/tmp/other/x", D),
    ("read", f"{HOME}/niji/ces-2027/.env", D),
    ("read", f"{HOME}/niji/ces-2027/certs/server.pem", D),
    ("read", f"{HOME}/niji/ces-2027/certs/server.key", D),
    ("read", f"{HOME}/offworld-nexus/x/.ssh/id_rsa", D),
    ("read", f"{HOME}/niji/ces-2027/.github/workflows/ci.yml", A),
    ("read", f"{HOME}/niji/ces-2027/.env.example", A),
    ("edit", f"{HOME}/niji/ces-2027/.github/workflows/ci.yml", D),
    ("edit", f"{HOME}/offworld-nexus/blastit/README.md", D),
    ("edit", f"{HOME}/offworld-nexus/some-sibling/ci.yml", D),
    ("edit", f"{HOME}/offworld-nexus/slipfork/.opencode/state/body.md", A),
]
WRITER_PATHS = [  # planner has `edit *` denied; everyone else may edit the checkout and worktrees
    ("edit", f"{HOME}/offworld-nexus/slipfork/.worktrees/171-permissions/AGENTS.md", A),
]
PLANNER_PATHS = [
    ("edit", f"{SCRATCH}/issue.md", A),
    ("edit", "/tmp/opencode/issue.md", A),
    ("edit", ".opencode/state/issue.md", A),
    ("edit", f"{HOME}/offworld-nexus/slipfork/.opencode/state/issue.md", A),
    ("edit", "crates/slipfork/src/cli.rs", D),
    ("edit", f"{HOME}/offworld-nexus/slipfork/.worktrees/171-permissions/AGENTS.md", D),
]

bad = 0
n_paths = 0
for agent in PATH_AGENTS:
    extra = PLANNER_PATHS if agent == "planner" else WRITER_PATHS
    for kind, path, want in PATHS + extra:
        n_paths += 1
        got = decide(agent, path, kind)
        if got != want:
            bad += 1
            print(f"FAIL {agent:12} want={want:5} got={got:5} {kind} {path}")
for agent, cases in list(CASES.items()):
    if not (root / ".opencode/agents" / f"{agent}.md").exists():
        print(f"SKIP {agent}: no agent file under {root}")
        del CASES[agent]
        continue
    for cmd, want in cases:
        got = decide(agent, cmd)
        if got != want:
            bad += 1
            print(f"FAIL {agent:12} want={want:5} got={got:5} {cmd}")
total = sum(len(c) for c in CASES.values()) + n_paths
print(f"{total - bad}/{total} cases as expected")
sys.exit(1 if bad else 0)
