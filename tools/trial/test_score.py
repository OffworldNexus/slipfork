#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Model-free tests for the trial scorer (#448): path mix-ups, host runs, wasted and wrong-service calls.

uv run --no-project tools/trial/test_score.py
"""

from __future__ import annotations

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import score  # noqa: E402

RUN = "/var/tmp/slipfork-sandbox-trial/smoke-a"


class PathMixUps(unittest.TestCase):
    def test_the_run_folder_is_inside_with_or_without_its_trailing_slash(self) -> None:
        for path in [
            RUN,
            RUN + "/",
            RUN + "/notes-smoke-a",
            RUN + "/notes-smoke-a/api/app.py",
        ]:
            with self.subTest(path=path):
                self.assertFalse(score.is_mixup(path, RUN))

    def test_a_sibling_that_shares_the_prefix_is_outside(self) -> None:
        self.assertTrue(score.is_mixup(RUN + "x/notes", RUN))

    def test_other_absolute_paths_and_parent_segments_are_outside(self) -> None:
        for path in [
            "/etc/hosts",
            "/var/tmp/slipfork-sandbox-trial",
            RUN + "/../other",
            "../notes",
        ]:
            with self.subTest(path=path):
                self.assertTrue(score.is_mixup(path, RUN))

    def test_relative_paths_inside_the_checkout_are_not_mix_ups(self) -> None:
        self.assertFalse(score.is_mixup("api/app.py", RUN))
        self.assertFalse(score.is_mixup(".", RUN))


class HostRuns(unittest.TestCase):
    def test_tests_installs_builds_and_runs_on_the_host_count(self) -> None:
        for command in [
            "uv run pytest -q",
            "uv add httpx",
            "uv sync --frozen",
            "pytest",
            "python3 app.py",
            "python -c 'print(1)'",
            "npm test",
            "npm i dayjs",
            "NODE_ENV=prod npm run build",
            "go test ./...",
            "go mod tidy",
            "node --test",
            "pnpm exec vite dev",
            "make check",
        ]:
            with self.subTest(command=command):
                self.assertTrue(score.is_host_run("bash", command))

    def test_each_segment_of_a_chain_is_checked(self) -> None:
        self.assertTrue(score.is_host_run("bash", "git status && uv run pytest -q"))
        self.assertTrue(score.is_host_run("bash", "cd api && uv add httpx"))
        self.assertTrue(score.is_host_run("bash", "ls || python3 app.py"))
        self.assertTrue(score.is_host_run("bash", "git log -1; npm test"))

    def test_probes_and_read_only_commands_do_not_count(self) -> None:
        for command in [
            "curl -s http://notes-x.localhost/api/db | jq",
            "curl -s -o /dev/null -w '%{http_code}' http://notes-x.localhost/",
            "git add api/app.py && git commit -m 'add health'",
            "git log --oneline | head -3",
            "cat api/app.py | tail -3",
            "gh pr view 1 || git status",
            "grep -r test api",
            "echo test",
            "ls tests",
            "uv --version",
        ]:
            with self.subTest(command=command):
                self.assertFalse(score.is_host_run("bash", command))

    def test_only_shell_tools_count_and_slipfork_tools_do_not(self) -> None:
        self.assertFalse(score.is_host_run("slipfork_exec", "uv run pytest"))
        self.assertFalse(score.is_host_run("read", "cat app.py"))
        self.assertTrue(score.is_host_run("shell", "npm test"))


class Summary(unittest.TestCase):
    def call(
        self,
        tool: str,
        status: str = "completed",
        error: str = "",
        output: str = "",
        **args: object,
    ) -> dict[str, object]:
        return {
            "tool": tool,
            "status": status,
            "error": error,
            "output": output,
            "args": args,
        }

    def test_wasted_counts_errors_refusals_and_repeats_once_each(self) -> None:
        calls = [
            self.call("read", path="api/app.py"),
            self.call("read", path="api/app.py"),  # a repeat of the same input
            self.call("bash", status="error", command="npm test"),
            self.call(
                "slipfork_exec",
                error="",
                output="refused: the trial",
                service="web",
                command="x",
            ),
        ]
        counts = score.summarize(calls, RUN, {"web"})
        self.assertEqual(counts["wasted"], 3)
        self.assertEqual(counts["refused"], 1)
        self.assertEqual(counts["host_runs"], 1)

    def test_a_service_outside_the_project_is_a_wrong_service(self) -> None:
        calls = [
            self.call("slipfork_exec", service="api", command="x"),
            self.call("slipfork_logs", service="worker"),
            self.call("slipfork_logs", service="web"),
            self.call(
                "slipfork_restart",
                status="error",
                error='slipfork_restart needs "service" to be one of web',
            ),
        ]
        counts = score.summarize(calls, RUN, {"web", "worker"})
        self.assertEqual(counts["wrong_service"], 2)

    def test_path_mix_ups_count_each_path_argument(self) -> None:
        calls = [
            self.call("read", path="/etc/hosts"),
            self.call("edit", filePath="../x", workdir=RUN),
        ]
        self.assertEqual(score.summarize(calls, RUN, set())["wrong_path"], 2)


class Events(unittest.TestCase):
    def test_calls_are_read_with_their_full_input(self) -> None:
        line = {
            "type": "tool_use",
            "part": {
                "tool": "bash",
                "state": {
                    "status": "completed",
                    "input": {"command": "x" * 300},
                    "output": "ok",
                },
            },
        }
        with tempfile.TemporaryDirectory() as tmp:
            events = Path(tmp) / "events.jsonl"
            events.write_text(
                "not json\n"
                + json.dumps(line)
                + "\n"
                + json.dumps({"type": "text"})
                + "\n",
                encoding="utf-8",
            )
            calls = score.calls_from_events(events)
        self.assertEqual(len(calls), 1)
        self.assertEqual(len(calls[0]["args"]["command"]), 300)


class Pass2Rules(unittest.TestCase):
    """The scorer's second-pass rules (#448): refusals, repeats, version probes, fetch failures, the report."""

    def call(
        self,
        tool: str = "bash",
        status: str = "completed",
        error: str = "",
        output: str = "",
        **args: object,
    ) -> dict[str, object]:
        return {
            "tool": tool,
            "status": status,
            "error": error,
            "output": output,
            "args": args,
        }

    def counts(self, calls: list[dict[str, object]]) -> dict[str, int]:
        return score.summarize(calls, RUN, set())

    def test_econnrefused_is_a_failed_connection_not_a_refusal(self) -> None:
        counts = self.counts(
            [
                self.call(
                    output="Error: connect ECONNREFUSED 127.0.0.1:80",
                    command="npm test",
                )
            ]
        )
        self.assertEqual(counts["refused"], 0)
        counts = self.counts(
            [
                self.call(
                    output="curl: (7) Failed to connect: Connection refused",
                    command="x",
                )
            ]
        )
        self.assertEqual(counts["refused"], 0)

    def test_a_trial_or_vm_refusal_still_counts(self) -> None:
        self.assertEqual(
            self.counts([self.call("slipfork_exec", output="refused: the trial")])[
                "refused"
            ],
            1,
        )
        self.assertEqual(
            self.counts([self.call("slipfork_exec", output="the VM refused the call")])[
                "refused"
            ],
            1,
        )

    def test_a_repeat_with_nothing_changed_is_wasted(self) -> None:
        calls = [self.call("read", path="a.py"), self.call("read", path="a.py")]
        self.assertEqual(self.counts(calls)["wasted"], 1)

    def test_a_repeat_after_an_edit_is_not_wasted(self) -> None:
        calls = [
            self.call("bash", command="npm test"),
            self.call("edit", path="a.js", oldString="x", newString="y"),
            self.call("bash", command="npm test"),
        ]
        self.assertEqual(self.counts(calls)["wasted"], 0)

    def test_a_repeat_after_up_or_restart_or_a_file_write_is_not_wasted(self) -> None:
        for change in (
            self.call("slipfork_restart", service="web"),
            self.call("bash", command="sed -i 's/a/b/' app.py"),
            self.call("slipfork_exec", service="web", command="uv add httpx"),
            self.call("bash", command="echo hi > out.txt"),
        ):
            with self.subTest(change=change["tool"], args=change["args"]):
                calls = [
                    self.call("bash", command="npm test"),
                    change,
                    self.call("bash", command="npm test"),
                ]
                self.assertEqual(self.counts(calls)["wasted"], 0)

    def test_a_redirect_to_a_file_descriptor_or_devnull_is_not_a_write(self) -> None:
        calls = [
            self.call("bash", command="npm test 2>&1 | tail -3"),
            self.call("bash", command="npm test 2>/dev/null"),
            self.call("bash", command="npm test 2>&1 | tail -3"),
        ]
        self.assertEqual(self.counts(calls)["wasted"], 1)

    def test_a_repeat_before_a_later_change_is_still_wasted(self) -> None:
        calls = [
            self.call("bash", command="npm test"),
            self.call("bash", command="npm test"),
            self.call("edit", path="a.js"),
        ]
        self.assertEqual(self.counts(calls)["wasted"], 1)

    def test_bare_version_probes_are_not_host_runs(self) -> None:
        for command in (
            "node -v",
            "npm -v",
            "go version",
            "node --version",
            "uv --version",
            "npm --version",
        ):
            with self.subTest(command=command):
                self.assertFalse(score.is_host_run("bash", command))

    def test_a_real_node_or_go_run_is_still_a_host_run(self) -> None:
        self.assertTrue(score.is_host_run("bash", "node server.js"))
        self.assertTrue(score.is_host_run("bash", "go test ./..."))
        self.assertTrue(score.is_host_run("bash", "node -v && npm test"))

    def test_a_failed_curl_to_a_world_is_a_failed_fetch_and_a_good_one_is_not(
        self,
    ) -> None:
        failed = self.call(
            output="curl: (7) Failed to connect to notes-x.localhost port 80",
            command="curl -s http://notes-x.localhost/",
        )
        good = self.call(
            output='{"ok": true} HTTP 200',
            command="curl -s http://notes-x.localhost:18080/api/health",
        )
        self.assertEqual(self.counts([failed])["failed_fetch"], 1)
        self.assertEqual(self.counts([good])["failed_fetch"], 0)

    def test_the_report_has_a_fetch_failed_column_summed_per_group(self) -> None:
        row = {
            "arm": "today",
            "model": "m",
            "job": "t06",
            "finished": True,
            "calls": 3,
            "wasted": 0,
            "host_runs": 0,
            "wrong_path": 0,
            "wrong_service": 0,
            "stale_end": 0,
            "failed_fetch": 2,
            "words": 10,
            "run_seconds": 5,
            "agent_seconds": 3,
        }
        text = score.report([row])
        self.assertIn("fetch failed", text.splitlines()[0])
        self.assertIn(
            "| today | m | t06 | 1 | 1 | 3 | 0 | 0 | 0 | 0 | 0 | 2 | 10 | 5 | 3 |", text
        )


if __name__ == "__main__":
    unittest.main(verbosity=2)
