#!/usr/bin/env -S uv run --no-project --script
# /// script
# requires-python = ">=3.12"
# dependencies = []
# ///
"""Model-free tests for the trial wrapper (trial #361, owner answer #383, A1).

    uv run --no-project tools/trial/test_slipfork_trial.py

Refusals run the real wrapper as a subprocess; each one exits before any VM call. The copy filters
run on real files and real tar bytes under TRIAL_ROOT/t361-tests, which the tests remove afterwards.
"""

from __future__ import annotations

import fcntl
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import slipfork_trial as wrapper  # noqa: E402

WRAPPER = Path(__file__).resolve().parent / "slipfork_trial.py"
TESTS = wrapper.TRIAL_ROOT / "t361-tests"
PROJECT = TESTS / "notes"


def run_wrapper(cwd: Path | str, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [str(WRAPPER), *args],
        cwd=cwd,
        capture_output=True,
        text=True,
        timeout=120,
        check=False,
    )


class TrialCase(unittest.TestCase):
    def setUp(self) -> None:
        shutil.rmtree(TESTS, ignore_errors=True)
        PROJECT.mkdir(parents=True)

    def tearDown(self) -> None:
        shutil.rmtree(TESTS, ignore_errors=True)


class Refusals(TrialCase):
    def test_refuses_every_subcommand_and_flag_outside_the_list(self) -> None:
        cases = [
            ["fork", "x"],
            ["drop", "x"],
            ["gc"],
            ["secret", "list"],
            ["down", "x"],
            ["doctor"],
            ["init"],
            ["up", "-F", "dev"],
            ["up", "--force"],
            ["status", "--force"],
            ["status", "-F"],
            ["logs"],
            ["logs", "web", "-f"],
            ["logs", "../x"],
            ["restart", "--force"],
            ["restart", "--service"],
            ["exec"],
            ["exec", "--"],
            ["exec", "web", "sh"],
            [],
        ]
        for args in cases:
            with self.subTest(args=args):
                done = run_wrapper(PROJECT, *args)
                self.assertEqual(done.returncode, 2, done.stdout + done.stderr)
                error = json.loads(done.stdout)["error"]
                self.assertEqual(error["code"], "trial-refused")
                self.assertTrue(
                    error["next"].startswith("call ") or "slipfork_" in error["next"]
                )

    def test_refuses_checkouts_outside_the_trial_folder(self) -> None:
        for cwd in ["/etc", "/var/tmp", str(wrapper.TRIAL_ROOT)]:
            with self.subTest(cwd=cwd):
                done = run_wrapper(cwd, "status", "--json")
                self.assertEqual(done.returncode, 2)
                self.assertEqual(
                    json.loads(done.stdout)["error"]["code"], "trial-refused"
                )

    def test_refuses_symlinked_and_forbidden_checkouts(self) -> None:
        (TESTS / "linked").symlink_to("/etc")
        (PROJECT / ".opencode").mkdir()
        for cwd in [TESTS / "linked", PROJECT / ".opencode"]:
            with self.subTest(cwd=str(cwd)):
                done = run_wrapper(cwd, "status", "--json")
                self.assertEqual(done.returncode, 2)
                self.assertEqual(
                    json.loads(done.stdout)["error"]["code"], "trial-refused"
                )


class BaseScrub(TrialCase):
    def test_the_authors_block_is_removed_and_an_address_left_refuses_the_base(
        self,
    ) -> None:
        import run_job

        base = TESTS / "base"
        (base / "api").mkdir(parents=True)
        (base / "api" / "pyproject.toml").write_text(
            '[project]\nname = "api"\nauthors = [\n    { name = "Someone", email = "someone@example.org" }\n]\n'
            "dependencies = []\n",
            encoding="utf-8",
        )
        run_job.scrub_personal_data(base)
        text = (base / "api" / "pyproject.toml").read_text(encoding="utf-8")
        self.assertNotIn("authors", text)
        self.assertIn("dependencies = []", text)
        (base / "README.md").write_text(
            "contact someone@example.org\n", encoding="utf-8"
        )
        with self.assertRaises(RuntimeError):
            run_job.scrub_personal_data(base)


class Resolution(TrialCase):
    def test_maps_a_project_folder_to_its_vm_folder(self) -> None:
        project = wrapper.resolve_project(str(PROJECT))
        self.assertEqual(project.run, "t361-tests")
        self.assertEqual(project.rest, ("notes",))
        self.assertEqual(project.vm_dir, "/var/lib/slipfork/trial-361-t361-tests/notes")

    def test_exec_starts_in_the_folder_of_the_services_image(self) -> None:
        (PROJECT / "Forkfile").write_text(
            "# forkfile: 0.1\n\nimage api {\n    service web {\n        port 8000\n    }\n}\n\n"
            "image tool . {\n    service job {\n        port 9000\n    }\n}\n"
        )
        project = wrapper.resolve_project(str(PROJECT))
        self.assertEqual(wrapper.service_context(project, "web"), "api")
        self.assertEqual(wrapper.service_context(project, "job"), ".")
        with self.assertRaises(wrapper.Refused):
            wrapper.service_context(project, "nope")

    def test_vm_git_runs_as_slipfork_with_hooks_off(self) -> None:
        project = wrapper.resolve_project(str(PROJECT))
        script = wrapper.remote_script(project, ["status", "--json"], ".")
        self.assertIn("runuser -u slipfork", script)
        self.assertIn("core.hooksPath=/dev/null", script)
        self.assertIn("core.fsmonitor=false", script)
        self.assertNotRegex(script, r"(?m)^git -C")
        self.assertNotRegex(script, r"(?m)^\s*'git -C")

    def test_check_args_passes_only_the_sandbox_surface(self) -> None:
        self.assertEqual(wrapper.check_args(["status", "--json"]), ["status", "--json"])
        self.assertEqual(
            wrapper.check_args(["restart", "--service", "web"]),
            ["restart", "--service", "web"],
        )
        self.assertEqual(
            wrapper.check_args(["exec", "web", "--", "sh", "-c", "echo hi"]),
            ["exec", "web", "--", "sh", "-c", "echo hi"],
        )
        self.assertEqual(
            wrapper.check_args(["exec", "--", "uv", "--version"]),
            ["exec", "--", "uv", "--version"],
        )


class Serialization(TrialCase):
    def test_a_second_slipfork_call_of_the_same_run_waits(self) -> None:
        locks = TESTS / "locks"
        first = wrapper.run_lock(locks, "run-a")
        second = os.open(locks / "run-a.lock", os.O_RDWR)
        try:
            with self.assertRaises(BlockingIOError):
                fcntl.flock(second, fcntl.LOCK_EX | fcntl.LOCK_NB)
        finally:
            os.close(second)
            os.close(first)


class CopyFilters(TrialCase):
    def test_mirror_up_keeps_regular_files_and_folders_only(self) -> None:
        (PROJECT / "a.txt").write_text("a")
        (PROJECT / "dir").mkdir()
        (PROJECT / "dir" / "b.txt").write_text("b")
        for hidden in [".git", ".opencode", "node_modules", ".venv"]:
            (PROJECT / hidden).mkdir()
            (PROJECT / hidden / "x").write_text("x")
        (PROJECT / "AGENTS.md").write_text("x")
        (PROJECT / "opencode.jsonc").write_text("{}")
        (TESTS / "outside-secret.txt").write_text("secret")
        (PROJECT / "link").symlink_to(TESTS / "outside-secret.txt")
        os.mkfifo(PROJECT / "pipe")
        blob, notes = wrapper.mirror_up(PROJECT)
        with tarfile.open(fileobj=io.BytesIO(blob)) as tar:
            names = sorted(member.name for member in tar.getmembers())
        self.assertEqual(names, ["a.txt", "dir", "dir/b.txt"])
        self.assertTrue(any("link (symlink)" in note for note in notes), notes)
        self.assertTrue(
            any("pipe (not a regular file)" in note for note in notes), notes
        )

    def test_copy_back_refuses_gitattributes(self) -> None:
        TESTS.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=TESTS) as scratch:
            project = Path(scratch) / "notes"
            project.mkdir()
            buffer = io.BytesIO()
            with tarfile.open(fileobj=buffer, mode="w") as tar:
                for name, data in (
                    ("ok.txt", b"ok"),
                    (".gitattributes", b"* text=auto\n"),
                    ("sub/.gitattributes", b"x text\n"),
                ):
                    info = tarfile.TarInfo(name)
                    info.size = len(data)
                    tar.addfile(info, io.BytesIO(data))
            _written, refused = wrapper.copy_back(buffer.getvalue(), project)
            self.assertTrue((project / "ok.txt").is_file())
            self.assertFalse((project / ".gitattributes").exists())
            self.assertFalse((project / "sub" / ".gitattributes").exists())
            self.assertEqual(
                sum("forbidden name" in note for note in refused), 2, refused
            )

    def test_copy_back_refuses_links_devices_and_escapes(self) -> None:
        secret = TESTS / "secret.txt"
        secret.write_text("keep")
        (PROJECT / "link_out").symlink_to(secret)

        buffer = io.BytesIO()
        with tarfile.open(fileobj=buffer, mode="w") as tar:

            def add_file(name: str, data: bytes) -> None:
                info = tarfile.TarInfo(name)
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))

            def add_special(
                name: str, kind: bytes, linkname: str = "", major: int = 0
            ) -> None:
                info = tarfile.TarInfo(name)
                info.type = kind
                info.linkname = linkname
                info.devmajor = major
                info.devminor = major
                tar.addfile(info)

            add_file("./ok.txt", b"ok")
            add_file("sub/ok2.txt", b"ok2")
            add_file(".git/config", b"x")
            add_file("opencode.jsonc", b"{}")
            add_file("AGENTS.md", b"x")
            add_file("node_modules/n.js", b"x")
            add_file("../escape.txt", b"x")
            add_file("/abs.txt", b"x")
            add_file("a/../../b.txt", b"x")
            add_special("ln", tarfile.SYMTYPE, linkname="/etc/hostname")
            add_special("hl", tarfile.LNKTYPE, linkname="ok.txt")
            add_special("dev", tarfile.CHRTYPE, major=1)
            add_special("pipe", tarfile.FIFOTYPE)
            add_file("link_out", b"overwrite")

        written, refused = wrapper.copy_back(buffer.getvalue(), PROJECT)

        self.assertEqual(sorted(written), ["ok.txt", "sub/ok2.txt"])
        self.assertEqual((PROJECT / "ok.txt").read_text(), "ok")
        self.assertEqual((PROJECT / "sub" / "ok2.txt").read_text(), "ok2")
        for absent in [
            ".git",
            "opencode.jsonc",
            "AGENTS.md",
            "node_modules",
            "ln",
            "hl",
            "dev",
            "pipe",
        ]:
            self.assertFalse(os.path.lexists(PROJECT / absent), absent)
        self.assertFalse(os.path.exists(TESTS / "escape.txt"))
        self.assertFalse(os.path.exists(TESTS / "b.txt"))
        self.assertFalse(os.path.exists("/abs.txt"))
        self.assertTrue(os.path.islink(PROJECT / "link_out"))
        self.assertEqual(secret.read_text(), "keep")
        self.assertGreaterEqual(len(refused), 9, refused)

    def test_status_keeps_only_this_projects_world_with_host_paths(self) -> None:
        vm = "/var/lib/slipfork/trial-361-t361-tests/notes"
        document = {
            "worlds": [
                {"world": "notes", "project": vm, "path": vm, "forks": []},
                {
                    "world": "lab",
                    "project": "/home/other/lab",
                    "path": "/home/other/lab",
                    "forks": [],
                },
            ]
        }
        out = wrapper.filter_status(json.dumps(document).encode(), vm, str(PROJECT))
        rows = json.loads(out)["worlds"]
        self.assertEqual([row["world"] for row in rows], ["notes"])
        self.assertEqual(rows[0]["project"], str(PROJECT))
        self.assertEqual(rows[0]["path"], str(PROJECT))

    def test_copy_back_keeps_the_mtime_of_unchanged_files(self) -> None:
        TESTS.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=TESTS) as scratch:
            project = Path(scratch) / "notes"
            project.mkdir()
            kept = project / "kept.txt"
            kept.write_text("same")
            os.utime(kept, (1_000_000, 1_000_000))
            changed = project / "changed.txt"
            changed.write_text("old")
            os.utime(changed, (1_000_000, 1_000_000))
            buffer = io.BytesIO()
            with tarfile.open(fileobj=buffer, mode="w") as tar:
                for name, data, mtime in (
                    ("kept.txt", b"same", 2_000_000),
                    ("changed.txt", b"new", 3_000_000),
                ):
                    info = tarfile.TarInfo(name)
                    info.size = len(data)
                    info.mtime = mtime
                    tar.addfile(info, io.BytesIO(data))
            written, _refused = wrapper.copy_back(buffer.getvalue(), project)
            self.assertEqual(written, ["changed.txt"])
            self.assertEqual(int(kept.stat().st_mtime), 1_000_000)
            self.assertEqual(int(changed.stat().st_mtime), 3_000_000)
            self.assertEqual(changed.read_text(), "new")

    def test_copy_back_keeps_a_host_edit_the_vm_never_changed(self) -> None:
        TESTS.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=TESTS) as scratch:
            project = Path(scratch) / "notes"
            project.mkdir()
            # app.py: the agent edited it while the call ran, so the VM still holds what it was sent.
            (project / "app.py").write_text("new")
            # other.py: only the VM changed it. conflict.py: the host and the VM both changed it.
            (project / "other.py").write_text("x")
            (project / "conflict.py").write_text("host-c")
            sent = {"app.py": b"old", "other.py": b"x", "conflict.py": b"c"}
            buffer = io.BytesIO()
            with tarfile.open(fileobj=buffer, mode="w") as tar:
                for name, data in (
                    ("app.py", b"old"),
                    ("other.py", b"vm-x"),
                    ("conflict.py", b"vm-c"),
                ):
                    info = tarfile.TarInfo(name)
                    info.size = len(data)
                    info.mtime = 2_000_000
                    tar.addfile(info, io.BytesIO(data))
            written, refused = wrapper.copy_back(buffer.getvalue(), project, sent)
            self.assertEqual(written, ["other.py"])
            self.assertEqual((project / "app.py").read_text(), "new")
            self.assertEqual((project / "other.py").read_text(), "vm-x")
            self.assertEqual((project / "conflict.py").read_text(), "host-c")
            self.assertEqual(len(refused), 1)
            self.assertIn("conflict.py", refused[0])


if __name__ == "__main__":
    unittest.main(verbosity=2)
