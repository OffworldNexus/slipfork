use std::fs;

use tempfile::TempDir;

use super::{LaunchRoots, ServiceLaunch, env_bind, project_binds};
use crate::world::runtime::nodes::NodeMount;
use slipfork_world::{BindSource, PodEnv};

/// `/project` is a dev-only bind: dropping `dev` leaves pods on the built rootfs alone.
#[test]
fn only_a_dev_world_binds_the_live_project() {
    let source = "# forkfile: 0.1\n\nimage base from python:3.13-slim {\n  service api {\n    run: sleep 3600\n  }\n}\n";
    let checked = slipfork_forkfile::compile_unrooted(source).expect("compile the fixture");
    let dev = checked.document.default_features();
    assert!(dev.contains("dev"));
    let binds = project_binds(&dev);
    assert_eq!(binds.len(), 1);
    assert_eq!(binds[0].destination, "/project");

    let bare = checked
        .document
        .resolve_features(true, &[])
        .expect("resolve an empty base");
    assert!(!bare.contains("dev"));
    assert!(
        project_binds(&bare).is_empty(),
        "a non-dev world must not see the live checkout"
    );
}

/// A `WORKDIR /app` + `COPY . /srv` stage overlays the context at both destinations; a
/// `COPY . .` stage keeps one `/app` overlay.
#[test]
fn a_dev_mount_binds_the_context_at_the_workdir_and_every_copy_destination() {
    let checked = slipfork_forkfile::compile_unrooted("# forkfile: 0.1\n\nfeatures {\n  dev\n}\n")
        .expect("compile the fixture");
    let dev = checked.document.default_features();
    let project = std::path::Path::new("/var/tmp/demo");
    let split = super::DevMount {
        image: "app".to_owned(),
        workdir: "/app".to_owned(),
        context: std::path::PathBuf::from("/var/tmp/demo"),
        context_rel: String::new(),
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

/// A subfolder context overlaid at `/project` is the pod's `/project` alone: the checkout bind is not
/// listed under it, and the folder stays pinned from the locked view, beneath the project root.
/// A subfolder that overlays elsewhere keeps the checkout bind at `/project`.
#[test]
fn a_subfolder_context_at_project_is_the_only_project_bind() {
    let checked = slipfork_forkfile::compile_unrooted("# forkfile: 0.1\n\nfeatures {\n  dev\n}\n")
        .expect("compile the fixture");
    let dev = checked.document.default_features();
    let project = std::path::Path::new("/var/tmp/demo");
    let api = super::DevMount {
        image: "api".to_owned(),
        workdir: "/project".to_owned(),
        context: std::path::PathBuf::from("/var/tmp/demo/api"),
        context_rel: "api".to_owned(),
        overlays: vec!["/project".to_owned()],
    };
    let binds = super::dev_binds(&dev, project, Some(&api));
    assert_eq!(
        binds.len(),
        1,
        "the checkout root must not share `/project`: {binds:?}"
    );
    assert_eq!(binds[0].destination, "/project");
    assert!(!binds[0].read_only, "a free subfolder stays writable");
    let BindSource::Context {
        project: pinned,
        rel,
    } = &binds[0].source
    else {
        panic!(
            "the subfolder is pinned beneath the project root: {:?}",
            binds[0].source
        );
    };
    assert_eq!(pinned.as_path(), project);
    assert_eq!(rel.as_path(), std::path::Path::new("api"));

    let elsewhere = super::DevMount {
        workdir: "/app".to_owned(),
        overlays: vec!["/app".to_owned()],
        ..api
    };
    let elsewhere_binds = super::dev_binds(&dev, project, Some(&elsewhere));
    let destinations: Vec<&str> = elsewhere_binds
        .iter()
        .map(|bind| bind.destination.as_str())
        .collect();
    assert_eq!(destinations, ["/project", "/app"]);
}

/// The world venv binds at the fixed pod path from its `envs/` subvolume, never the checkout.
#[test]
fn the_pod_venv_binds_the_world_subvolume_and_never_the_checkout() {
    let env = std::path::Path::new("/var/tmp/store/envs/w/dev");
    let bind = env_bind(env, "/opt/slipfork/venv");
    assert_eq!(bind.destination, "/opt/slipfork/venv");
    assert!(!bind.read_only, "pods re-sync the venv in place");
    let BindSource::Host(source) = &bind.source else {
        panic!("the venv is a host subvolume, not a bundle file");
    };
    assert_eq!(source.as_path(), env);
    assert!(
        !source.starts_with("/var/tmp/demo")
            && !source.components().any(|part| part.as_os_str() == ".venv"),
        "a pod venv bind must never point at the checkout's `.venv`"
    );
}

fn touch(root: &TempDir, relative: &str) {
    let path = root.path().join(relative);
    fs::create_dir_all(path.parent().expect("fixture parent")).expect("create fixture dirs");
    fs::write(path, b"#!/bin/sh\n").expect("write fixture binary");
}

/// A rootfs that ships `/bin/sh`, the interpreter every shebang-`sh` fixture needs to run.
fn image_rootfs() -> TempDir {
    let rootfs = TempDir::new().expect("rootfs");
    touch(&rootfs, "bin/sh");
    rootfs
}

fn resolve_launch(
    project: &std::path::Path,
    env: &std::path::Path,
    container_workdir: &str,
    rootfs: &std::path::Path,
    path: &str,
    command: &str,
) -> ServiceLaunch {
    let roots = LaunchRoots {
        project,
        dev: None,
        env,
        workdir: container_workdir,
        rootfs,
        nodes: &[],
    };
    ServiceLaunch::resolve(&roots, path, command).expect("resolve the launch")
}

fn path_of(launch: &ServiceLaunch) -> String {
    launch
        .env
        .iter()
        .find(|entry| entry.key == "PATH")
        .map(|entry| entry.value.clone())
        .expect("resolved launch carries PATH")
}

/// #230: `host_backing` resolves a path under a nested overlay through the longest overlay, so a
/// container path under `/app/src` backs the context root's own file, never `src/` beneath it.
#[test]
fn host_backing_resolves_a_nested_overlay_to_the_context_root() {
    let project = std::path::Path::new("/var/tmp/demo");
    let dev = super::DevMount {
        image: "app".to_owned(),
        workdir: "/app".to_owned(),
        context: std::path::PathBuf::from("/var/tmp/demo"),
        context_rel: String::new(),
        overlays: vec!["/app".to_owned(), "/app/src".to_owned()],
    };
    let roots = LaunchRoots {
        project,
        dev: Some(&dev),
        env: std::path::Path::new("/var/tmp/store/envs/w/app"),
        workdir: "/app",
        rootfs: std::path::Path::new("/var/tmp/rootfs"),
        nodes: &[],
    };
    assert_eq!(
        super::host_backing(&roots, "/app/src/x"),
        Some(std::path::PathBuf::from("/var/tmp/demo/x"))
    );
    assert_eq!(
        super::host_backing(&roots, "/app/y"),
        Some(std::path::PathBuf::from("/var/tmp/demo/y"))
    );
}

/// #168, #244: a whole-context `COPY . /srv/copy` outside the `WORKDIR` backs its subtree with the
/// context root, as the nested #230 case does. The sibling `/srv/copybook` shares only a string
/// prefix, not a path component, so it never resolves through that overlay.
#[test]
fn host_backing_resolves_a_non_nested_copy_to_the_context_root() {
    let project = std::path::Path::new("/var/tmp/demo");
    let dev = super::DevMount {
        image: "app".to_owned(),
        workdir: "/app".to_owned(),
        context: std::path::PathBuf::from("/var/tmp/demo"),
        context_rel: String::new(),
        overlays: vec!["/app".to_owned(), "/srv/copy".to_owned()],
    };
    let roots = LaunchRoots {
        project,
        dev: Some(&dev),
        env: std::path::Path::new("/var/tmp/store/envs/w/app"),
        workdir: "/app",
        rootfs: std::path::Path::new("/var/tmp/rootfs"),
        nodes: &[],
    };
    assert_eq!(
        super::host_backing(&roots, "/srv/copy/node_modules"),
        Some(std::path::PathBuf::from("/var/tmp/demo/node_modules"))
    );
    assert_eq!(
        super::host_backing(&roots, "/srv/copy/front/src/x"),
        Some(std::path::PathBuf::from("/var/tmp/demo/front/src/x"))
    );
    assert_eq!(super::host_backing(&roots, "/srv/copybook/x"), None);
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
fn uv_run_resolves_to_the_world_venv_binary_without_the_wrapper() {
    let project = TempDir::new().expect("project");
    let env = TempDir::new().expect("world venv");
    let rootfs = image_rootfs();
    touch(&env, "bin/uvicorn");
    let launch = resolve_launch(
        project.path(),
        env.path(),
        "/project",
        rootfs.path(),
        super::DEFAULT_PATH,
        "@uv run uvicorn app.main:app --reload --host 0.0.0.0 --port 8000",
    );
    assert_eq!(
        launch.argv,
        [
            "/opt/slipfork/venv/bin/uvicorn",
            "app.main:app",
            "--reload",
            "--host",
            "0.0.0.0",
            "--port",
            "8000"
        ]
    );
    assert!(path_of(&launch).starts_with("/opt/slipfork/venv/bin:"));
    assert!(path_of(&launch).ends_with(super::DEFAULT_PATH));
    assert!(
        launch
            .env
            .iter()
            .any(|entry| entry.key == "VIRTUAL_ENV" && entry.value == "/opt/slipfork/venv")
    );
}

/// A venv shebang resolves on the host through its symlinks: the `python3 -> python -> /usr/...`
/// chain is judged inside the image, so a shebang whose interpreter the image lacks is named.
fn write_venv_script(env: &TempDir, bin: &str) {
    let venv = env.path().join("bin");
    fs::create_dir_all(&venv).expect("create the venv bin");
    fs::write(
        venv.join(bin),
        format!("#!/opt/slipfork/venv/bin/python3\nprint('{bin}')\n"),
    )
    .expect("write the console script");
    std::os::unix::fs::symlink("python", venv.join("python3")).expect("python3 link");
    std::os::unix::fs::symlink("/usr/local/bin/python3.14", venv.join("python"))
        .expect("python link");
}

#[test]
fn a_shebang_interpreter_the_image_lacks_is_named_not_left_to_the_kernel() {
    let project = TempDir::new().expect("project");
    let env = TempDir::new().expect("world venv");
    write_venv_script(&env, "granian");
    let rootfs = image_rootfs();
    let roots = LaunchRoots {
        project: project.path(),
        dev: None,
        env: env.path(),
        workdir: "/project",
        rootfs: rootfs.path(),
        nodes: &[],
    };
    let error = ServiceLaunch::resolve(
        &roots,
        super::DEFAULT_PATH,
        "@uv run granian --interface wsgi app:app",
    )
    .err()
    .expect("a missing interpreter must refuse the launch");
    assert_eq!(
        error.message,
        "`/opt/slipfork/venv/bin/granian` runs `/opt/slipfork/venv/bin/python3`, which the image does not provide"
    );
    assert!(
        error
            .remedy
            .as_deref()
            .is_some_and(|remedy| remedy.contains("the image whose `FROM` built the venv")),
        "{error:?}"
    );

    let image = image_rootfs();
    fs::create_dir_all(image.path().join("usr/local/bin")).expect("image bin");
    fs::write(image.path().join("usr/local/bin/python3.14"), b"#!elf\n").expect("image python");
    let launch = resolve_launch(
        project.path(),
        env.path(),
        "/project",
        image.path(),
        super::DEFAULT_PATH,
        "@uv run granian --interface wsgi app:app",
    );
    assert_eq!(
        launch.argv[0], "/opt/slipfork/venv/bin/granian",
        "an image that ships the interpreter execs the venv binary"
    );

    // A shim that links out of its own `bin` folder is not read for its shebang: the check never
    // opens a file beside the link's target.
    let outer = TempDir::new().expect("outer");
    let linked = outer.path().join("env");
    fs::create_dir_all(linked.join("bin")).expect("linked venv bin");
    fs::write(
        outer.path().join("outside-tool"),
        "#!/opt/slipfork/venv/bin/python3\n",
    )
    .expect("the linked script");
    std::os::unix::fs::symlink("../../outside-tool", linked.join("bin/granian"))
        .expect("the link out of the folder");
    let outside = LaunchRoots {
        project: project.path(),
        dev: None,
        env: &linked,
        workdir: "/project",
        rootfs: rootfs.path(),
        nodes: &[],
    };
    assert!(
        ServiceLaunch::resolve(
            &outside,
            super::DEFAULT_PATH,
            "@uv run granian --interface wsgi app:app",
        )
        .is_ok(),
        "a shim that links out of its folder is not read for its shebang"
    );
}

#[test]
fn pnpm_exec_resolves_to_the_workspace_shim_in_a_subdirectory() {
    let project = TempDir::new().expect("project");
    let env = TempDir::new().expect("world venv");
    let rootfs = image_rootfs();
    touch(&project, "front/node_modules/.bin/vite");
    let launch = resolve_launch(
        project.path(),
        env.path(),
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
    let env = TempDir::new().expect("world venv");
    let rootfs = image_rootfs();
    let launch = resolve_launch(
        project.path(),
        env.path(),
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

/// A flag-first `uv run` never matches the direct-bin grammar. The world venv is image-global, so
/// a documented `uv run <bin>` resolves to it from any workdir, never reading the checkout.
#[test]
fn a_flag_first_command_falls_back_and_the_venv_is_workdir_independent() {
    let project = TempDir::new().expect("project");
    let env = TempDir::new().expect("world venv");
    let rootfs = image_rootfs();
    touch(&env, "bin/uvicorn");
    touch(&project, ".venv/bin/uvicorn");
    let flag_first = resolve_launch(
        project.path(),
        env.path(),
        "/project",
        rootfs.path(),
        super::DEFAULT_PATH,
        "@uv run -m uvicorn",
    );
    assert_eq!(flag_first.argv, ["/bin/sh", "-c", "uv run -m uvicorn"]);
    let foreign = resolve_launch(
        project.path(),
        env.path(),
        "/opt/app",
        rootfs.path(),
        super::DEFAULT_PATH,
        "@uv run uvicorn app.main:app",
    );
    assert_eq!(
        foreign.argv,
        ["/opt/slipfork/venv/bin/uvicorn", "app.main:app"]
    );
}

/// The checkout's own `.venv` is never a launch source for `uv`, even when it holds the binary.
#[test]
fn a_host_venv_binary_is_never_launched_for_uv() {
    let project = TempDir::new().expect("project");
    let env = TempDir::new().expect("world venv");
    let rootfs = image_rootfs();
    touch(&project, ".venv/bin/uvicorn");
    let launch = resolve_launch(
        project.path(),
        env.path(),
        "/project",
        rootfs.path(),
        super::DEFAULT_PATH,
        "@uv run uvicorn app.main:app",
    );
    assert_eq!(
        launch.argv,
        ["/bin/sh", "-c", "uv run uvicorn app.main:app"],
        "an empty world venv must fall back to the wrapper, not the checkout's `.venv`"
    );
}

/// Under a dev overmount, `@pnpm exec` resolves its shim from the world-owned env the pod sees,
/// never from the host checkout's `node_modules`. The host copy below is the wrong one: the pod
/// must launch the env's shim, and a shim only the host has must fall back to the wrapper.
#[test]
fn a_pnpm_shim_under_an_overmount_resolves_from_the_env_not_the_host() {
    let project = disk_temp("slipfork-node-launch-proj-");
    let store = disk_temp("slipfork-node-launch-env-");
    let rootfs = disk_temp("slipfork-node-launch-rootfs-");
    touch(&rootfs, "bin/sh");
    touch(&project, "front/node_modules/.bin/host-only");
    touch(&store, "app.node.front/.bin/vite");
    let overmount = [NodeMount {
        target: "/project/front/node_modules".to_owned(),
        env: store.path().join("app.node.front"),
    }];
    let roots = LaunchRoots {
        project: project.path(),
        dev: None,
        env: store.path(),
        workdir: "/project/front",
        rootfs: rootfs.path(),
        nodes: &overmount,
    };
    let from_env = ServiceLaunch::resolve(&roots, "/image/bin", "@pnpm exec vite dev --port 5173")
        .expect("resolve the overmount launch");
    assert_eq!(
        from_env.argv,
        [
            "/project/front/node_modules/.bin/vite",
            "dev",
            "--port",
            "5173"
        ],
        "the overmount's shim launches in place of the host path"
    );
    let host_only = ServiceLaunch::resolve(&roots, "/image/bin", "@pnpm exec host-only")
        .expect("resolve the host-only launch");
    assert_eq!(
        host_only.argv,
        ["/bin/sh", "-c", "pnpm exec host-only"],
        "a shim only the host holds is hidden by the overmount, so the wrapper runs in the pod"
    );
}

/// A disk-backed temporary directory: fixtures never land on the RAM-backed `/tmp`.
fn disk_temp(prefix: &str) -> TempDir {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in("/var/tmp")
        .expect("create a /var/tmp directory")
}
