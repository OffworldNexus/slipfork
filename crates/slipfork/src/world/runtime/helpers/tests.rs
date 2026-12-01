use std::fs;

use tempfile::TempDir;

use super::{ServiceLaunch, project_binds};
use slipfork_world::PodEnv;

/// `/project` is a dev-only bind: dropping `dev` leaves pods on the built rootfs alone.
#[test]
fn only_a_dev_world_binds_the_live_project() {
    let source = "# forkfile: 0.1\n\nimage base from python:3.13-slim {\n  service api {\n    run: sleep 3600\n  }\n}\n";
    let checked = slipfork_forkfile::compile(source).expect("compile the fixture");
    let dev = checked.document.default_features();
    assert!(dev.contains("dev"));
    let binds = project_binds(&dev, std::path::Path::new("/var/tmp/demo"));
    assert_eq!(binds.len(), 1);
    assert_eq!(binds[0].destination, "/project");

    let bare = checked
        .document
        .resolve_features(true, &[])
        .expect("resolve an empty base");
    assert!(!bare.contains("dev"));
    assert!(
        project_binds(&bare, std::path::Path::new("/var/tmp/demo")).is_empty(),
        "a non-dev world must not see the live checkout"
    );
}

/// A `WORKDIR /app` + `COPY . /srv` stage overlays the context at both destinations; a
/// `COPY . .` stage keeps one `/app` overlay.
#[test]
fn a_dev_mount_binds_the_context_at_the_workdir_and_every_copy_destination() {
    let checked = slipfork_forkfile::compile("# forkfile: 0.1\n\nfeatures {\n  dev\n}\n")
        .expect("compile the fixture");
    let dev = checked.document.default_features();
    let project = std::path::Path::new("/var/tmp/demo");
    let split = super::DevMount {
        workdir: "/app".to_owned(),
        context: std::path::PathBuf::from("/var/tmp/demo"),
        overlays: vec!["/app".to_owned(), "/srv".to_owned()],
    };
    let binds = super::dev_binds(&dev, project, Some(&split));
    let destinations: Vec<&str> = binds.iter().map(|bind| bind.destination.as_str()).collect();
    assert_eq!(destinations, ["/project", "/app", "/srv"]);
    assert!(
        binds.iter().all(|bind| bind.destination != "/"),
        "a dev bind must never overlay the rootfs root"
    );

    let same = super::DevMount {
        overlays: vec!["/app".to_owned()],
        ..split
    };
    let same_binds = super::dev_binds(&dev, project, Some(&same));
    let destinations: Vec<&str> = same_binds
        .iter()
        .map(|bind| bind.destination.as_str())
        .collect();
    assert_eq!(destinations, ["/project", "/app"]);
}

fn touch(root: &TempDir, relative: &str) {
    let path = root.path().join(relative);
    fs::create_dir_all(path.parent().expect("fixture parent")).expect("create fixture dirs");
    fs::write(path, b"#!/bin/sh\n").expect("write fixture binary");
}

fn path_of(launch: &ServiceLaunch) -> String {
    launch
        .env
        .iter()
        .find(|entry| entry.key == "PATH")
        .map(|entry| entry.value.clone())
        .expect("resolved launch carries PATH")
}

#[test]
fn merge_path_prefers_a_declared_forkfile_path_then_the_image_path() {
    let declared = vec![PodEnv::new("PATH", "/declared/bin")];
    let image = vec!["PATH=/image/bin".to_owned()];
    assert_eq!(super::merge_path(&declared, &image), "/declared/bin");
    assert_eq!(super::merge_path(&[], &image), "/image/bin");
    assert_eq!(super::merge_path(&[], &[]), super::DEFAULT_PATH);

    let mut env = vec![
        PodEnv::new("PATH", "/declared/bin"),
        PodEnv::new("HOME", "/root"),
    ];
    super::upsert_env(&mut env, vec![PodEnv::new("PATH", "/shim:/declared/bin")]);
    assert_eq!(env.iter().filter(|entry| entry.key == "PATH").count(), 1);
    assert_eq!(env[1].value, "/shim:/declared/bin");
}

#[test]
fn uv_run_resolves_to_the_project_venv_binary_without_the_wrapper() {
    let project = TempDir::new().expect("project");
    let rootfs = TempDir::new().expect("rootfs");
    touch(&project, ".venv/bin/uvicorn");
    let launch = ServiceLaunch::resolve(
        project.path(),
        "/project",
        rootfs.path(),
        super::DEFAULT_PATH,
        "@uv run uvicorn app.main:app --reload --host 0.0.0.0 --port 8000",
    );
    assert_eq!(
        launch.argv,
        [
            "/project/.venv/bin/uvicorn",
            "app.main:app",
            "--reload",
            "--host",
            "0.0.0.0",
            "--port",
            "8000"
        ]
    );
    assert!(path_of(&launch).starts_with("/project/.venv/bin:"));
    assert!(path_of(&launch).ends_with(super::DEFAULT_PATH));
    assert!(
        launch
            .env
            .iter()
            .any(|entry| entry.key == "VIRTUAL_ENV" && entry.value == "/project/.venv")
    );
}

#[test]
fn pnpm_exec_resolves_to_the_workspace_shim_in_a_subdirectory() {
    let project = TempDir::new().expect("project");
    let rootfs = TempDir::new().expect("rootfs");
    touch(&project, "front/node_modules/.bin/vite");
    let launch = ServiceLaunch::resolve(
        project.path(),
        "/project/front",
        rootfs.path(),
        "/image/bin",
        "@pnpm exec vite dev --host 0.0.0.0 --port 5173",
    );
    assert_eq!(
        launch.argv,
        [
            "/project/front/node_modules/.bin/vite",
            "dev",
            "--host",
            "0.0.0.0",
            "--port",
            "5173"
        ]
    );
    assert_eq!(
        path_of(&launch),
        "/project/front/node_modules/.bin:/image/bin"
    );
    assert!(
        !launch.env.iter().any(|entry| entry.key == "VIRTUAL_ENV"),
        "a node wrapper must not export a Python venv"
    );
}

#[test]
fn a_missing_shim_keeps_the_original_wrapper() {
    let project = TempDir::new().expect("project");
    let rootfs = TempDir::new().expect("rootfs");
    let launch = ServiceLaunch::resolve(
        project.path(),
        "/project",
        rootfs.path(),
        super::DEFAULT_PATH,
        "@uv run python -m app.worker",
    );
    assert_eq!(
        launch.argv,
        ["/bin/sh", "-c", "uv run python -m app.worker"]
    );
    assert!(launch.env.is_empty());
}

#[test]
fn a_flag_first_command_and_a_foreign_workdir_both_fall_back() {
    let project = TempDir::new().expect("project");
    let rootfs = TempDir::new().expect("rootfs");
    touch(&project, ".venv/bin/uvicorn");
    let flag_first = ServiceLaunch::resolve(
        project.path(),
        "/project",
        rootfs.path(),
        super::DEFAULT_PATH,
        "@uv run -m uvicorn",
    );
    assert_eq!(flag_first.argv, ["/bin/sh", "-c", "uv run -m uvicorn"]);
    let foreign = ServiceLaunch::resolve(
        project.path(),
        "/opt/app",
        rootfs.path(),
        super::DEFAULT_PATH,
        "@uv run uvicorn app.main:app",
    );
    assert_eq!(
        foreign.argv,
        ["/bin/sh", "-c", "uv run uvicorn app.main:app"]
    );
}
