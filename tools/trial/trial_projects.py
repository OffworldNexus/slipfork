"""The trial's projects (#448): the three fixtures under tools/trial/projects, the services each runs at its base,
and how a run's base is built: a copy of a fixture, with the job's seeded fault when it has one.

A base is a git repository under the trial identity. It carries no author block and no address other than the
trial's: a base whose files or git log name any other address is refused, not written.
"""

from __future__ import annotations

import hashlib
import json
import re
import shutil
import subprocess
from dataclasses import dataclass
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
FIXTURES = REPO / "tools" / "trial" / "projects"
TRIAL_ROOT = Path("/var/tmp/slipfork-sandbox-trial")
BASES = TRIAL_ROOT / "bases-v3"
LABEL = re.compile(r"^[a-z0-9][a-z0-9-]{0,24}$")
TRIAL_ADDRESS = "trial@slipfork.invalid"
TRIAL_IGNORE = (".opencode/", ".slipfork/", ".forks/")
COPY_SKIP = (
    ".git",
    ".venv",
    "node_modules",
    ".svelte-kit",
    "__pycache__",
    ".pytest_cache",
)
ADDRESS = re.compile(r"[\w.+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}")
AUTHOR_BLOCK = re.compile(r"(?ms)^authors = \[.*?^\]\n")


@dataclass(frozen=True)
class Project:
    name: str
    services: tuple[str, ...]  # the service ids the base Forkfile declares
    images: tuple[
        str, ...
    ]  # the image ids: a service call that names one is a wrong-service call


PROJECTS: dict[str, Project] = {
    "notes": Project("notes", services=("web", "front"), images=("api", "front")),
    "node": Project("node", services=("web",), images=("web",)),
    "go": Project("go", services=("web", "worker"), images=("app",)),
}

# A seeded fault: (project, seed) -> (file, text that must occur once, its replacement).
SEEDS: dict[tuple[str, str], tuple[str, str, str]] = {
    ("notes", "crash"): (
        "api/app.py",
        "import os\n",
        "import os\nfrom api.settings import DB_NAME  # seeded fault\n",
    ),
    ("node", "crash"): (
        "server.js",
        "const port =",
        'require("./lib/formatter"); // seeded fault\nconst port =',
    ),
    ("go", "crash"): (
        "cmd/web/main.go",
        "func main() {\n",
        'func main() {\n\tif os.Getenv("LEDGER_LIMIT") == "" {\n\t\tpanic("LEDGER_LIMIT is not set")\n\t}\n',
    ),
}


def git(*args: str, cwd: Path) -> str:
    done = subprocess.run(
        ["git", *args], cwd=cwd, capture_output=True, text=True, check=False
    )
    if done.returncode != 0:
        raise RuntimeError(
            f"git {' '.join(args)} rc={done.returncode}: {done.stderr.strip()[-300:]}"
        )
    return done.stdout


def read_texts(base: Path) -> dict[str, str]:
    """The text of every readable file in the base's working tree (not its .git)."""
    texts: dict[str, str] = {}
    for path in base.rglob("*"):
        rel = path.relative_to(base)
        if ".git" in rel.parts or not path.is_file():
            continue
        try:
            texts[rel.as_posix()] = path.read_text(encoding="utf-8")
        except UnicodeDecodeError:
            continue
    return texts


def find_leaks(texts: dict[str, str], log_addresses: list[str]) -> list[str]:
    """Files, and git log addresses, that name an address other than the trial's."""
    leaks = []
    for path, text in texts.items():
        if any(found != TRIAL_ADDRESS for found in ADDRESS.findall(text)):
            leaks.append(path)
    leaks += [
        f"git log: {address}"
        for address in log_addresses
        if address and address != TRIAL_ADDRESS
    ]
    return leaks


def scrub(base: Path) -> None:
    """Drops the author blocks a fixture could carry: a pyproject's authors, a package.json's author."""
    for path in base.rglob("pyproject.toml"):
        if ".venv" not in path.parts:
            path.write_text(
                AUTHOR_BLOCK.sub("", path.read_text(encoding="utf-8")), encoding="utf-8"
            )
    for path in base.rglob("package.json"):
        if "node_modules" not in path.parts:
            data = json.loads(path.read_text(encoding="utf-8"))
            for key in ("author", "contributors"):
                data.pop(key, None)
            path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def apply_seed(base: Path, project: str, seed: str | None) -> None:
    if seed is None:
        return
    path, old, new = SEEDS[(project, seed)]
    target = base / path
    text = target.read_text(encoding="utf-8")
    if text.count(old) != 1:
        raise RuntimeError(
            f"the seed {project}/{seed} does not match {path} exactly once"
        )
    target.write_text(text.replace(old, new, 1), encoding="utf-8")


def fixture_digest(project: str, seed: str | None) -> str:
    """A digest of the fixture's files and the seed, so a changed fixture never reuses an older base."""
    digest = hashlib.sha256(repr(seed).encode())
    root = FIXTURES / project
    for path in sorted(p for p in root.rglob("*") if p.is_file()):
        if any(part in COPY_SKIP for part in path.relative_to(root).parts):
            continue
        digest.update(str(path.relative_to(root)).encode())
        digest.update(path.read_bytes())
    return digest.hexdigest()


def build_base(project: str, seed: str | None, bases: Path = BASES) -> Path:
    """The base for (project, seed): built once per fixture digest, reused by every run of that kind, refused if it leaks."""
    if project not in PROJECTS:
        raise RuntimeError(f"no project {project}")
    kind = seed or "plain"
    base = bases / f"{project}-{kind}-{fixture_digest(project, seed)[:12]}"
    if (base / ".git").is_dir():
        return base
    if base.exists():
        raise RuntimeError(
            f"{base} exists without a repository; remove it by hand and retry"
        )
    base.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(FIXTURES / project, base, ignore=shutil.ignore_patterns(*COPY_SKIP))
    apply_seed(base, project, seed)
    gitignore = base / ".gitignore"
    lines = (
        gitignore.read_text(encoding="utf-8").splitlines() if gitignore.exists() else []
    )
    gitignore.write_text(
        "\n".join(lines + [x for x in TRIAL_IGNORE if x not in lines]) + "\n",
        encoding="utf-8",
    )
    scrub(base)
    git("init", "-q", "-b", "main", cwd=base)
    git("config", "user.name", "trial", cwd=base)
    git("config", "user.email", TRIAL_ADDRESS, cwd=base)
    git("config", "commit.gpgsign", "false", cwd=base)
    git("add", "-A", cwd=base)
    git("commit", "-q", "-m", f"trial base: {project} {kind}", cwd=base)
    leaks = find_leaks(
        read_texts(base), git("log", "--all", "--format=%ae%n%ce", cwd=base).split()
    )
    if leaks:
        shutil.rmtree(base)
        raise RuntimeError(
            f"an address other than the trial's is in the {project} base at {leaks}; fix the fixture"
        )
    return base
