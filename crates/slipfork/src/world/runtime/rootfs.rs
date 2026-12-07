//! Rootfs-anchored executable and symlink resolution for container launches.
//!
//! Checking `rootfs.join(path).is_file()` on the host lets the host kernel follow absolute
//! symlinks (`/app/.venv/bin/python -> /usr/local/bin/python3.13`, merged-`/usr` `/bin -> /usr/bin`)
//! against the **host** `/`: a binary present inside the image is skipped when the host lacks that
//! path, and a broken link inside the image falsely passes when the host happens to carry the
//! target. Walking components against `rootfs` keeps every `/` and `..` clamped inside the image
//! while leaving `argv[0]` at the symlink path so Python `PEP 405` `pyvenv.cfg` discovery works.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

/// Kernel `MAXSYMLINKS` bound (`include/linux/namei.h`), preventing cyclic link loops.
const MAX_SYMLINKS: usize = 40;

#[derive(Debug, Clone)]
enum Segment {
    Root,
    Cur,
    Parent,
    Normal(OsString),
}

fn segments(path: &Path) -> Vec<Segment> {
    path.components()
        .map(|component| match component {
            Component::RootDir | Component::Prefix(_) => Segment::Root,
            Component::CurDir => Segment::Cur,
            Component::ParentDir => Segment::Parent,
            Component::Normal(name) => Segment::Normal(name.to_os_string()),
        })
        .collect()
}

fn host_path(rootfs: &Path, stack: &[OsString]) -> PathBuf {
    let mut out = rootfs.to_path_buf();
    for part in stack {
        out.push(part);
    }
    out
}

/// The host path of the regular file `container_path` resolves to, with `/` anchored at `rootfs`.
pub(super) fn resolve_file_in_rootfs(rootfs: &Path, container_path: &str) -> Option<PathBuf> {
    let mut stack: Vec<OsString> = Vec::new();
    let mut pending: VecDeque<Segment> = segments(Path::new(container_path)).into();
    let mut hops = 0usize;

    while let Some(segment) = pending.pop_front() {
        match segment {
            Segment::Root => stack.clear(),
            Segment::Cur => {}
            Segment::Parent => {
                stack.pop();
            }
            Segment::Normal(name) => {
                let mut candidate = host_path(rootfs, &stack);
                candidate.push(&name);
                let Ok(meta) = fs::symlink_metadata(&candidate) else {
                    return None;
                };
                if meta.file_type().is_symlink() {
                    hops += 1;
                    if hops > MAX_SYMLINKS {
                        return None;
                    }
                    let Ok(target) = fs::read_link(&candidate) else {
                        return None;
                    };
                    for next in segments(&target).into_iter().rev() {
                        pending.push_front(next);
                    }
                } else if pending.is_empty() {
                    return meta.is_file().then_some(candidate);
                } else if meta.is_dir() {
                    stack.push(name);
                } else {
                    return None;
                }
            }
        }
    }

    let file = host_path(rootfs, &stack);
    fs::symlink_metadata(&file)
        .is_ok_and(|meta| meta.is_file())
        .then_some(file)
}

/// Returns `true` when `container_path` resolves to a regular file with `/` anchored at `rootfs`.
pub(super) fn is_file_in_rootfs(rootfs: &Path, container_path: &str) -> bool {
    resolve_file_in_rootfs(rootfs, container_path).is_some()
}

/// The host path of the regular file `shim` resolves to. Absolute link targets are judged inside
/// `rootfs` (`uv`'s `bin/python -> /usr/local/bin/python3.13`); relative links stay on the host
/// beside the shim, which is where a venv keeps them.
pub(super) fn resolve_shim(shim: &Path, rootfs: &Path) -> Option<PathBuf> {
    let mut current = shim.to_path_buf();
    for _ in 0..=MAX_SYMLINKS {
        let meta = fs::symlink_metadata(&current).ok()?;
        if !meta.file_type().is_symlink() {
            return meta.is_file().then_some(current);
        }
        let target = fs::read_link(&current).ok()?;
        if target.is_absolute() {
            return resolve_file_in_rootfs(rootfs, target.to_str()?);
        }
        let parent = current.parent()?;
        current = parent.join(target);
    }
    None
}

/// Returns `true` when a `/project`-bound shim exists as a file, resolving container-absolute
/// symlink targets (such as `uv`'s `.venv/bin/python -> /usr/local/bin/python3.13`) inside `rootfs`.
pub(super) fn shim_exists(shim: &Path, rootfs: &Path) -> bool {
    resolve_shim(shim, rootfs).is_some()
}

/// Whether a world-owned venv's `bin/python` runs inside the image: the link resolves through the
/// image to an executable file. A missing, empty, dangling, or non-executable venv is stale, so its
/// setup must run again instead of being skipped on a recorded digest.
pub(super) fn venv_python_ready(env: &Path, rootfs: &Path) -> bool {
    resolve_shim(&env.join("bin/python"), rootfs)
        .and_then(|file| fs::metadata(file).ok())
        .is_some_and(|meta| meta.permissions().mode() & 0o111 != 0)
}

/// The idle gate's disk check: every image in `uv_images` binds a usable world-owned venv at
/// `envs/<world>/<image>`. Disk decides: a deleted, empty, or broken env is stale even when the
/// world's head, bundles, and recorded `uv sync` digest all still match.
pub(crate) fn uv_envs_ready<'a>(
    layout: &slipfork_world::StoreLayout,
    world: &slipfork_world::WorldName,
    uv_images: impl IntoIterator<Item = &'a str>,
    images: &BTreeMap<String, crate::world::ImageHead>,
) -> bool {
    uv_images.into_iter().all(|image| {
        images
            .get(image)
            .is_some_and(|head| venv_python_ready(&layout.world_env(world, image), &head.rootfs))
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use tempfile::TempDir;

    use super::super::helpers::{LaunchRoots, ServiceLaunch};
    use super::{is_file_in_rootfs, uv_envs_ready, venv_python_ready};

    use std::collections::BTreeMap;
    use std::path::Path;

    use slipfork_world::{NodeKey, StoreLayout, WorldName};

    use crate::world::ImageHead;

    /// A sealed-image head whose rootfs is the fixture directory; only `rootfs` is read here.
    fn image_head(rootfs: &Path) -> ImageHead {
        ImageHead {
            key: NodeKey::world(&[], "fixture"),
            rootfs: rootfs.to_path_buf(),
            inherited_env: Vec::new(),
            argv: Vec::new(),
            workdir: "/".to_owned(),
            state: "built".to_owned(),
        }
    }

    fn disk_temp(prefix: &str) -> TempDir {
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in("/var/tmp")
            .expect("create /var/tmp directory")
    }

    fn write_exec(root: &TempDir, relative: &str) {
        let path = root.path().join(relative);
        fs::create_dir_all(path.parent().expect("fixture parent")).expect("create fixture dirs");
        fs::write(path, b"#!/bin/sh\n").expect("write fixture binary");
    }

    /// Launch roots for a fixture whose venv is not exercised (the image answers everything).
    fn roots<'a>(
        project: &'a std::path::Path,
        env: &'a std::path::Path,
        workdir: &'a str,
        rootfs: &'a std::path::Path,
    ) -> LaunchRoots<'a> {
        LaunchRoots {
            project,
            dev: None,
            env,
            workdir,
            rootfs,
            nodes: &[],
        }
    }

    /// A matching head over a deleted `envs/<world>/<image>` is not ready: disk decides, so the idle
    /// gate reconciles and re-syncs instead of reporting `up to date`. The venv is real: its
    /// `bin/python` links to an executable inside the image.
    #[test]
    fn a_deleted_uv_env_under_a_matching_head_is_not_ready() {
        let root = disk_temp("slipfork-uvenv-ready-");
        let rootfs = disk_temp("slipfork-uvenv-image-");
        write_exec(&rootfs, "usr/bin/python3");
        fs::set_permissions(
            rootfs.path().join("usr/bin/python3"),
            fs::Permissions::from_mode(0o755),
        )
        .expect("make the image interpreter executable");
        let layout = StoreLayout::at(root.path().join("store"));
        let world = WorldName::parse("demo").expect("world name");
        let env = layout.world_env(&world, "app");
        fs::create_dir_all(env.join("bin")).expect("venv bin");
        symlink("/usr/bin/python3", env.join("bin/python")).expect("venv python link");
        let images = BTreeMap::from([("app".to_owned(), image_head(rootfs.path()))]);

        assert!(
            uv_envs_ready(&layout, &world, ["app"], &images),
            "a healthy venv under a matching head is ready"
        );
        fs::remove_dir_all(&env).expect("delete the venv");
        assert!(
            !uv_envs_ready(&layout, &world, ["app"], &images),
            "a deleted venv under a matching head must re-sync"
        );
    }

    #[test]
    fn venv_absolute_symlink_resolves_inside_rootfs_instead_of_host() {
        let project = disk_temp("slipfork-venv-proj-");
        let rootfs = disk_temp("slipfork-venv-rootfs-");

        // Target path intentionally absent on the host so `Path::is_file()` on the host fails.
        let missing_on_host = "/usr/local/bin/slipfork-nonexistent-host-python3.13";
        assert!(
            !std::path::Path::new(missing_on_host).exists(),
            "host must not carry the synthetic interpreter path"
        );
        write_exec(
            &rootfs,
            "usr/local/bin/slipfork-nonexistent-host-python3.13",
        );
        symlink(
            "slipfork-nonexistent-host-python3.13",
            rootfs.path().join("usr/local/bin/python"),
        )
        .expect("base-image relative python symlink");

        fs::create_dir_all(rootfs.path().join("app/.venv/bin")).expect("create venv bin");
        symlink(missing_on_host, rootfs.path().join("app/.venv/bin/python"))
            .expect("venv absolute python symlink");
        symlink("python", rootfs.path().join("app/.venv/bin/python3"))
            .expect("chained venv python3 symlink");

        let path = "/app/.venv/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
        let launch = ServiceLaunch::resolve(
            &roots(project.path(), project.path(), "/app", rootfs.path()),
            path,
            "python -m app.worker",
        )
        .expect("resolve the launch");
        assert_eq!(
            launch.argv,
            ["/app/.venv/bin/python", "-m", "app.worker"],
            "must exec `/app/.venv/bin/python` so PEP 405 pyvenv.cfg activates `/app/.venv`"
        );

        let explicit = ServiceLaunch::resolve(
            &roots(project.path(), project.path(), "/app", rootfs.path()),
            path,
            "/app/.venv/bin/python3 -m app.worker",
        )
        .expect("resolve the launch");
        assert_eq!(
            explicit.argv,
            ["/app/.venv/bin/python3", "-m", "app.worker"]
        );

        // Reverse host-leak guard: `/bin/sh` exists on every Linux host, yet this rootfs has no
        // `/bin/sh` — a symlink inside `rootfs` to `/bin/sh` is dangling inside the container.
        symlink("/bin/sh", rootfs.path().join("app/.venv/bin/host-leak"))
            .expect("dangling container symlink to host /bin/sh");
        assert!(
            !is_file_in_rootfs(rootfs.path(), "/app/.venv/bin/host-leak"),
            "an absolute symlink must never fall through to the host rootfs"
        );

        // Cyclic symlinks terminate cleanly without overflowing or hanging.
        symlink("loop-b", rootfs.path().join("app/.venv/bin/loop-a")).expect("loop-a");
        symlink("loop-a", rootfs.path().join("app/.venv/bin/loop-b")).expect("loop-b");
        assert!(!is_file_in_rootfs(rootfs.path(), "/app/.venv/bin/loop-a"));

        // `..` above `/` clamps to `rootfs` just like the kernel VFS root.
        assert!(is_file_in_rootfs(
            rootfs.path(),
            "/../../../../usr/local/bin/python"
        ));
    }

    #[test]
    fn world_venv_symlink_to_container_interpreter_unwraps_uv_run() {
        let project = disk_temp("slipfork-uv-proj-");
        let env = disk_temp("slipfork-uv-env-");
        let rootfs = disk_temp("slipfork-uv-rootfs-");
        write_exec(
            &rootfs,
            "usr/local/bin/slipfork-nonexistent-host-python3.13",
        );
        fs::create_dir_all(env.path().join("bin")).expect("create world venv");
        symlink(
            "/usr/local/bin/slipfork-nonexistent-host-python3.13",
            env.path().join("bin/python"),
        )
        .expect("uv venv python symlink into container base image");

        let launch = ServiceLaunch::resolve(
            &roots(project.path(), env.path(), "/project", rootfs.path()),
            "/usr/local/bin:/usr/bin:/bin",
            "@uv run python -m app.worker",
        )
        .expect("resolve the launch");
        assert_eq!(
            launch.argv,
            ["/opt/slipfork/venv/bin/python", "-m", "app.worker"]
        );
    }

    /// A venv is ready only when its `bin/python` resolves through the image to an executable
    /// file: an empty, dangling, or non-executable env is stale and must be re-synced.
    #[test]
    fn venv_python_is_ready_only_when_the_image_executes_it() {
        let env = disk_temp("slipfork-ready-env-");
        let rootfs = disk_temp("slipfork-ready-rootfs-");
        assert!(
            !venv_python_ready(env.path(), rootfs.path()),
            "an empty env is stale"
        );

        fs::create_dir_all(env.path().join("bin")).expect("create venv bin");
        symlink("/usr/local/bin/python3.14", env.path().join("bin/python"))
            .expect("venv python link");
        assert!(
            !venv_python_ready(env.path(), rootfs.path()),
            "a link the image cannot resolve is stale"
        );

        write_exec(&rootfs, "usr/local/bin/python3.14");
        fs::set_permissions(
            rootfs.path().join("usr/local/bin/python3.14"),
            fs::Permissions::from_mode(0o644),
        )
        .expect("clear the execute bit");
        assert!(
            !venv_python_ready(env.path(), rootfs.path()),
            "a non-executable interpreter is stale"
        );

        fs::set_permissions(
            rootfs.path().join("usr/local/bin/python3.14"),
            fs::Permissions::from_mode(0o755),
        )
        .expect("set the execute bit");
        assert!(venv_python_ready(env.path(), rootfs.path()));

        fs::remove_file(env.path().join("bin/python")).expect("remove the venv link");
        assert!(
            !venv_python_ready(env.path(), rootfs.path()),
            "a deleted interpreter link is stale"
        );
    }

    /// The idle gate reads disk: an env subvolume deleted under a matching head (or re-created
    /// empty) must re-sync, so `up` never prints `up to date` over a service with no packages.
    #[test]
    fn uv_envs_are_ready_only_while_disk_still_holds_them() {
        let store = disk_temp("slipfork-uv-store-");
        let rootfs = disk_temp("slipfork-uv-rootfs-");
        let layout = slipfork_world::StoreLayout::at(store.path());
        let world = slipfork_world::WorldName::parse("uvlab").expect("valid world name");
        let images = std::collections::BTreeMap::from([(
            "app".to_owned(),
            crate::world::ImageHead {
                key: slipfork_world::NodeKey::from_digest([9; 32]),
                rootfs: rootfs.path().to_path_buf(),
                inherited_env: Vec::new(),
                argv: Vec::new(),
                workdir: "/".to_owned(),
                state: "built".to_owned(),
            },
        )]);
        let env = layout.world_env(&world, "app");
        let uv = || uv_envs_ready(&layout, &world, ["app"], &images);
        assert!(!uv(), "a missing env is stale");

        fs::create_dir_all(env.join("bin")).expect("recreate the env subvolume");
        assert!(!uv(), "an empty env is stale");

        write_exec(&rootfs, "usr/local/bin/python3.14");
        fs::set_permissions(
            rootfs.path().join("usr/local/bin/python3.14"),
            fs::Permissions::from_mode(0o755),
        )
        .expect("set the execute bit");
        symlink("/usr/local/bin/python3.14", env.join("bin/python")).expect("venv python link");
        assert!(
            uv(),
            "a venv whose interpreter runs inside the image is ready"
        );
        assert!(
            uv_envs_ready(&layout, &world, std::iter::empty::<&str>(), &images),
            "a world without a uv image has nothing to re-sync"
        );

        fs::remove_dir_all(&env).expect("delete the env subvolume");
        assert!(!uv(), "a deleted env under a matching head is stale");
    }
}
