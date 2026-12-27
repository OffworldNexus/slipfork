//! Pure path/env/resource helpers for the world boot runtime.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use super::rootfs::{is_file_in_rootfs, shim_exists};
use slipfork_forkfile::{DirectBin, FeatureSet, UV_PROJECT_VENV, direct_bin};
use slipfork_world::{Bind, BindSource, BootFailure, PodEnv};

use super::dev::{DevMount, host_path, strip_dir, venv_targets};
use super::nodes::{NodeMount, overmount_backing, overmount_bin_backing};

const DEFAULT_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// The `/project` bind: the checkout as world-init's locked view, never the host path.
pub(super) fn project_bind() -> Bind {
    Bind {
        source: BindSource::Checkout,
        destination: "/project".to_owned(),
        read_only: false,
    }
}

/// The `/project` bind a pod gets: only a `dev` world sees the live checkout.
pub(super) fn project_binds(features: &FeatureSet) -> Vec<Bind> {
    if features.contains("dev") {
        vec![project_bind()]
    } else {
        Vec::new()
    }
}

/// The binds a `dev` pod gets: the checkout at `/project` plus every Dockerfile destination the
/// stage's live context must overlay (`WORKDIR`, whole-context `COPY` destination). `/` is never
/// a bind target. A subfolder overlaid at `/project` is that path's whole content, so the checkout
/// bind is left out and the folder is the only mount at `/project`: a second mount at the same path
/// would compete with it, and the pod's `/project` must be the folder, never the checkout root.
pub(super) fn dev_binds(
    features: &FeatureSet,
    project: &Path,
    mount: Option<&DevMount>,
) -> Vec<Bind> {
    let mut binds = match mount {
        Some(mount) if mount.owns_project() => Vec::new(),
        _ => project_binds(features),
    };
    if let Some(mount) = mount {
        for destination in mount.overlays.iter().filter(|dest| dest.as_str() != "/") {
            binds.push(Bind {
                source: BindSource::Context {
                    project: project.to_path_buf(),
                    rel: PathBuf::from(&mount.context_rel),
                },
                destination: destination.clone(),
                read_only: false,
            });
        }
    }
    binds
}

/// The bind of one world-owned `uv` venv subvolume at `destination`: [`UV_PROJECT_VENV`], or the
/// live context's own `.venv` it masks. Read-write, and only ever the `envs/<world>/<image>`
/// subvolume: a pod never reaches the checkout's `.venv`.
pub(super) fn env_bind(env: &Path, destination: &str) -> Bind {
    Bind {
        source: BindSource::Host(env.to_path_buf()),
        destination: destination.to_owned(),
        read_only: false,
    }
}

pub(super) fn merge_env(
    resolved: &BTreeMap<String, BTreeMap<String, (String, bool)>>,
    subject: &str,
    image: Option<&str>,
    port: Option<u16>,
) -> Vec<PodEnv> {
    let mut merged = BTreeMap::new();
    for component in image.into_iter().chain(std::iter::once(subject)) {
        if let Some(vars) = resolved.get(component) {
            for (key, (value, _)) in vars {
                merged.insert(key.clone(), value.clone());
            }
        }
    }
    if let Some(port) = port {
        merged.insert("PORT".to_owned(), port.to_string());
    }
    merged
        .into_iter()
        .map(|(key, value)| PodEnv::new(&key, &value))
        .collect()
}

pub(super) fn shell_command(command: &str) -> String {
    command.strip_prefix('@').unwrap_or(command).to_owned()
}

/// The effective launch `PATH`: a `Forkfile` `env` entry wins over the image `ENV`, which wins
/// over the sandbox default.
pub(super) fn merge_path(pod_env: &[PodEnv], inherited_env: &[String]) -> String {
    pod_env
        .iter()
        .find(|entry| entry.key == "PATH")
        .map(|entry| entry.value.clone())
        .or_else(|| {
            inherited_env
                .iter()
                .find_map(|pair| pair.strip_prefix("PATH=").map(str::to_owned))
        })
        .unwrap_or_else(|| DEFAULT_PATH.to_owned())
}

/// Replaces `PATH`/`VIRTUAL_ENV` in the merged pod env instead of appending duplicate keys.
pub(super) fn upsert_env(env: &mut Vec<PodEnv>, entries: Vec<PodEnv>) {
    for entry in entries {
        env.retain(|existing| existing.key != entry.key);
        env.push(entry);
    }
}

/// The host and container roots one launch resolves against.
pub(super) struct LaunchRoots<'a> {
    /// The host checkout the `/project` bind exposes.
    pub(super) project: &'a Path,
    /// This image's live mount, when its pods get one: the build context that backs its `WORKDIR`.
    pub(super) dev: Option<&'a DevMount>,
    /// The host venv subvolume of this image, bound at [`UV_PROJECT_VENV`] inside the pod.
    pub(super) env: &'a Path,
    /// The container workdir the command runs in.
    pub(super) workdir: &'a str,
    /// The image rootfs every in-image symlink target is judged against.
    pub(super) rootfs: &'a Path,
    /// The node overmounts this image's pods get: each in-pod `node_modules` and its host subvolume.
    pub(super) nodes: &'a [NodeMount],
}

/// A resolved service launch: the exact argv to exec plus any additive env entries that point
/// package managers at the project's own shims.
pub(super) struct ServiceLaunch {
    /// Executable argv handed to the pod (`/opt/slipfork/venv/bin/uvicorn …` when resolvable).
    pub(super) argv: Vec<String>,
    /// Additive `PATH`/`VIRTUAL_ENV` entries, empty when the wrapper could not be removed.
    pub(super) env: Vec<PodEnv>,
}

/// One `@tool exec` prefix already rewritten away from its `corepack`/`uv` wrapper.
struct ResolvedPrefix {
    /// Container-absolute path of the real binary, e.g. `/opt/slipfork/venv/bin/uvicorn`.
    program: String,
    /// Verbatim remainder after the binary token, including its leading separator.
    rest: String,
    /// Container directory prepended to `PATH`.
    bin_dir: String,
    /// `VIRTUAL_ENV` for a Python venv wrapper.
    venv: Option<String>,
}

impl ServiceLaunch {
    /// Resolves a service `run:` command directly to the installed binary, removing the
    /// `@uv run`/`@pnpm exec` startup cost only when the shim really exists.
    ///
    /// Commands that still carry shell metacharacters run through `/bin/sh -c` — now without the
    /// wrapper when the shim resolved — so `$port` substitutions and quoting stay byte-for-byte.
    pub(super) fn resolve(
        roots: &LaunchRoots<'_>,
        path: &str,
        command: &str,
    ) -> Result<Self, BootFailure> {
        let (text, trusted_absolute, env) = match resolve_wrapper(roots, command)? {
            Some(prefix) => {
                let env = prefix_env(&prefix, path);
                (format!("{}{}", prefix.program, prefix.rest), true, env)
            }
            None => (shell_command(command), false, Vec::new()),
        };
        Ok(Self {
            argv: exec_argv(roots.rootfs, path, &text, trusted_absolute),
            env,
        })
    }
}

/// The host path that backs `container_path` in this launch: the venv subvolume for everything
/// under [`UV_PROJECT_VENV`] or the live context's masked `.venv`, the checkout for the workdir.
/// Any other path is the image's own.
fn host_backing(roots: &LaunchRoots<'_>, container_path: &str) -> Option<PathBuf> {
    if let Some(host) = overmount_backing(roots.nodes, container_path) {
        return Some(host);
    }
    let masked = venv_targets(roots.dev);
    if let Some(rest) = std::iter::once(UV_PROJECT_VENV)
        .chain(masked.iter().map(String::as_str))
        .find_map(|venv| strip_dir(container_path, venv))
    {
        return Some(roots.env.join(rest));
    }
    // Only paths under the WORKDIR or a whole-context overlay (#168, #244) reach the live context here;
    // `host_path` then resolves the longest overlay, so a nested destination (#230) never maps to its
    // parent's directory.
    let overlaid = roots.dev.is_some_and(|mount| {
        mount
            .overlays
            .iter()
            .any(|dest| strip_dir(container_path, dest).is_some())
    });
    if !overlaid {
        strip_dir(container_path, roots.workdir)?;
    }
    host_path(roots.dev, roots.project, container_path)
}

/// The shebang interpreter of `shim` when the image cannot run it, so a missing interpreter is
/// named as such instead of surfacing as the kernel's `No such file or directory`.
///
/// Only a direct absolute `#!/path` line is checked; `#!/usr/bin/env` and binaries have nothing
/// to check. A venv or workdir path resolves on the host through its symlinks, and the image
/// judges every absolute target it reaches, so `bin/python -> /usr/bin/python3` is checked inside
/// the image.
fn missing_shebang_interpreter(roots: &LaunchRoots<'_>, shim: &Path) -> Option<String> {
    let mut head = [0u8; 256];
    let read = shim_head(shim, &mut head)?;
    let text = String::from_utf8_lossy(&head[..read]).into_owned();
    let interpreter = text
        .strip_prefix("#!")?
        .lines()
        .next()?
        .split_whitespace()
        .next()?;
    if !interpreter.starts_with('/') || interpreter == "/usr/bin/env" {
        return None;
    }
    let present = match host_backing(roots, interpreter) {
        Some(host) => shim_exists(&host, roots.rootfs),
        None => is_file_in_rootfs(roots.rootfs, interpreter),
    };
    (!present).then(|| interpreter.to_owned())
}

/// Reads the first bytes of the shim `shim` names. Only a link that stays in the shim's own folder
/// is followed, so the check never opens a file that lies outside it.
fn shim_head(shim: &Path, head: &mut [u8]) -> Option<usize> {
    let folder = slipfork_world::HeldFolder::open(shim.parent()?).ok()?;
    let mut file = folder.linked_file(Path::new(shim.file_name()?)).ok()??;
    file.read(head).ok()
}

/// The host directory that holds `direct`'s shims. A `uv` run reads only the image's venv
/// subvolume, never the checkout's `.venv`; other tools read their directory under the workdir.
fn host_bin_dir(roots: &LaunchRoots<'_>, direct: &DirectBin<'_>) -> Option<PathBuf> {
    if direct.tool.name == "uv" {
        return Some(roots.env.join("bin"));
    }
    if let Some(host) = overmount_bin_backing(roots.nodes, &direct.bin_dir(roots.workdir)) {
        return Some(host);
    }
    host_path(roots.dev, roots.project, roots.workdir).map(|dir| dir.join(direct.exec.bin_dir))
}

/// Rewrites `@uv run <bin> …` / `@pnpm exec <bin> …` to the installed binary when it exists.
///
/// A shim whose shebang interpreter the image lacks is refused by name, never launched.
fn resolve_wrapper(
    roots: &LaunchRoots<'_>,
    command: &str,
) -> Result<Option<ResolvedPrefix>, BootFailure> {
    let Some(direct) = direct_bin(command) else {
        return Ok(None);
    };
    let Some(bin_dir) = host_bin_dir(roots, &direct) else {
        return Ok(None);
    };
    let shim = bin_dir.join(direct.bin);
    if !shim_exists(&shim, roots.rootfs) {
        return Ok(None);
    }
    if let Some(interpreter) = missing_shebang_interpreter(roots, &shim) {
        return Err(BootFailure::with_remedy(
            format!(
                "`{}` runs `{interpreter}`, which the image does not provide",
                direct.program(roots.workdir)
            ),
            "build the setup and the service from one image that ships that interpreter (the image whose `FROM` built the venv)",
        ));
    }
    Ok(Some(ResolvedPrefix {
        program: direct.program(roots.workdir),
        rest: direct.rest.to_owned(),
        bin_dir: direct.bin_dir(roots.workdir),
        venv: (direct.tool.name == "uv").then(|| UV_PROJECT_VENV.to_owned()),
    }))
}

/// Prepends the shim directory to the pod's effective `PATH` and, for `uv`, exports `VIRTUAL_ENV`.
fn prefix_env(prefix: &ResolvedPrefix, path: &str) -> Vec<PodEnv> {
    let mut env = vec![PodEnv::new("PATH", &format!("{}:{path}", prefix.bin_dir))];
    if let Some(venv) = &prefix.venv {
        env.push(PodEnv::new("VIRTUAL_ENV", venv));
    }
    env
}

/// Builds the final argv, falling back to `/bin/sh -c` for shell syntax or an unresolved binary.
fn exec_argv(rootfs: &Path, path: &str, text: &str, trusted_absolute: bool) -> Vec<String> {
    if !has_shell_meta(text) {
        let parts: Vec<&str> = text.split_ascii_whitespace().collect();
        if let Some((program, rest)) = parts.split_first() {
            if trusted_absolute {
                let mut argv = Vec::with_capacity(parts.len());
                argv.push((*program).to_owned());
                argv.extend(rest.iter().map(|arg| (*arg).to_owned()));
                return argv;
            }
            if let Some(resolved) = resolve_in_rootfs(rootfs, path, program) {
                let mut argv = Vec::with_capacity(parts.len());
                argv.push(resolved);
                argv.extend(rest.iter().map(|arg| (*arg).to_owned()));
                return argv;
            }
        }
    }
    vec!["/bin/sh".to_owned(), "-c".to_owned(), text.to_owned()]
}

fn has_shell_meta(text: &str) -> bool {
    text.bytes().any(|byte| {
        matches!(
            byte,
            b'|' | b'&'
                | b';'
                | b'<'
                | b'>'
                | b'('
                | b')'
                | b'$'
                | b'`'
                | b'"'
                | b'\''
                | b'\\'
                | b'*'
                | b'?'
                | b'['
                | b']'
                | b'#'
                | b'~'
                | b'='
                | b'%'
                | b'{'
                | b'}'
                | b'!'
                | b'\n'
                | b'\r'
        )
    })
}

fn resolve_in_rootfs(rootfs: &Path, path: &str, program: &str) -> Option<String> {
    if program.contains('/') {
        let relative = program.trim_start_matches('/');
        return is_file_in_rootfs(rootfs, relative).then(|| {
            if program.starts_with('/') {
                program.to_owned()
            } else {
                format!("/{program}")
            }
        });
    }
    for dir in path.split(':').filter(|dir| !dir.is_empty()) {
        let relative = format!("{}/{program}", dir.trim_start_matches('/'));
        if is_file_in_rootfs(rootfs, &relative) {
            return Some(format!("/{relative}"));
        }
    }
    None
}

#[cfg(test)]
mod tests;
