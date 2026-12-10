//! The JS workspace layouts `NodeWorkspace::resolve` refuses, and the one it accepts, written as real
//! files under a project. The non-live resolver test and the live binary test share them, so both
//! refuse the same layouts with the same words.

#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

/// The lockfile directory every layout lives in.
pub const LOCKDIR: &str = "front";

/// A layout the resolver refuses: its name, its writer, and the cause line the refusal starts with.
pub struct Layout {
    pub name: &'static str,
    pub write: fn(&Path),
    pub cause: &'static str,
}

/// Every layout the workspace refuses, each with the exact cause its refusal names.
pub const LAYOUTS: &[Layout] = &[
    Layout {
        name: "a glob that matches no directory",
        write: matches_no_directory,
        cause: "`missing/*` in `front/pnpm-workspace.yaml` matches no package directory with a package.json",
    },
    Layout {
        name: "a package outside the lockfile directory",
        write: leaves_the_lockfile_directory,
        cause: "`../shared` in `front/pnpm-workspace.yaml` climbs out of `front` with `..`",
    },
    Layout {
        name: "a nested workspace",
        write: nests_a_workspace,
        cause: "`front/packages/a` declares its own workspace in `front/packages/a/pnpm-workspace.yaml`",
    },
    Layout {
        name: "a symlinked package.json",
        write: symlinks_a_manifest,
        cause: "`front/packages/a/package.json` is a symlink while expanding `packages/*` in `front/pnpm-workspace.yaml`",
    },
];

const FORKFILE: &str = "# forkfile: 0.1\n\nimage frontend ./front {\n    service front {\n        port 5173\n        route /\n\n        run: @pnpm exec vite dev --host 0.0.0.0 --port $port\n    }\n}\n";
const DOCKERFILE: &str = "FROM node:22-slim\n\nWORKDIR /project/front\n";
const MANIFEST: &str = "{\n  \"name\": \"front\",\n  \"private\": true\n}\n";
const PACKAGE: &str =
    "{\n  \"name\": \"pkg\",\n  \"version\": \"0.0.0\",\n  \"private\": true\n}\n";

/// The project every layout shares: the Forkfile, the front image's Dockerfile and manifest. The
/// layout writes the workspace file and whatever packages it needs under `front/`.
fn scaffold(project: &Path) -> PathBuf {
    let front = project.join(LOCKDIR);
    fs::create_dir_all(&front).expect("create front directory");
    fs::write(project.join("Forkfile"), FORKFILE).expect("write Forkfile");
    fs::write(front.join("Dockerfile"), DOCKERFILE).expect("write Dockerfile");
    fs::write(front.join("package.json"), MANIFEST).expect("write package.json");
    front
}

fn package_dir(front: &Path, name: &str) -> PathBuf {
    let dir = front.join("packages").join(name);
    fs::create_dir_all(&dir).expect("create the package directory");
    dir
}

fn matches_no_directory(project: &Path) {
    let front = scaffold(project);
    fs::write(
        front.join("pnpm-workspace.yaml"),
        "packages:\n  - 'missing/*'\n",
    )
    .expect("write pnpm-workspace.yaml");
}

fn leaves_the_lockfile_directory(project: &Path) {
    let front = scaffold(project);
    fs::write(
        front.join("pnpm-workspace.yaml"),
        "packages:\n  - '../shared'\n",
    )
    .expect("write pnpm-workspace.yaml");
}

fn nests_a_workspace(project: &Path) {
    let front = scaffold(project);
    fs::write(
        front.join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\n",
    )
    .expect("write pnpm-workspace.yaml");
    let package = package_dir(&front, "a");
    fs::write(package.join("package.json"), PACKAGE).expect("write packages/a/package.json");
    fs::write(
        package.join("pnpm-workspace.yaml"),
        "packages:\n  - 'inner/*'\n",
    )
    .expect("write the nested pnpm-workspace.yaml");
}

fn symlinks_a_manifest(project: &Path) {
    let front = scaffold(project);
    fs::write(
        front.join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\n",
    )
    .expect("write pnpm-workspace.yaml");
    package_dir(&front, "a");
    let real = package_dir(&front, "b");
    fs::write(real.join("package.json"), PACKAGE).expect("write packages/b/package.json");
    symlink("../b/package.json", front.join("packages/a/package.json"))
        .expect("symlink packages/a/package.json");
}

/// The accepted control: two real packages under `packages/*`.
pub fn two_packages(project: &Path) {
    let front = scaffold(project);
    fs::write(
        front.join("pnpm-workspace.yaml"),
        "packages:\n  - 'packages/*'\n",
    )
    .expect("write pnpm-workspace.yaml");
    for name in ["a", "b"] {
        let dir = package_dir(&front, name);
        fs::write(dir.join("package.json"), PACKAGE).expect("write the package manifest");
    }
}
