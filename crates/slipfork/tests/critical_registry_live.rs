//! Protected live journey: a private loopback `Distribution v2` registry behind a `401` Bearer
//! challenge, the shipped `slipfork` binary, and a real Btrfs image store.
//!
//! `private/base` and `private/tools` are tiny real OCI images (config plus one gzip tar layer).
//! The journey logs in with a Basic-checked `/token`, pulls the base, then builds an image whose
//! `Dockerfile` is `FROM` the base plus `COPY --from` the tools image. Every `/v2/private/...`
//! request must carry the minted bearer token; the credential never appears in any stream, the
//! build report, or the sealed rootfs. A non-Btrfs host or a missing `crun` FAILS CLOSED.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde_json::Value;
use slipfork_image::ImageLayout;
use slipfork_world::{BtrfsEngine, Dirtiness, StoreLayout, WorldEngine, is_btrfs_path};

#[path = "support/registry.rs"]
mod registry;

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

use lab_daemons::{LabDaemons, StopOnDrop};
#[path = "critical_registry/loopback.rs"]
mod loopback;
use loopback::*;
#[path = "critical_registry/lab.rs"]
mod lab;
use lab::*;

const USER: &str = "octo";
const SECRET: &str = "s3cret";
const TOKEN: &str = "lab-token";
const OCI_MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const OCI_CONFIG: &str = "application/vnd.oci.image.config.v1+json";
const GZIP_LAYER: &str = "application/vnd.oci.image.layer.v1.tar+gzip";
const MOUNT_REMEDY: &str = "mount -o user_subvol_rm_allowed,noatime <device> <mount>";

// ---------------------------------------------------------------------------------------------
// Fail-closed Btrfs scratch root (copied from the image suite's private support module).
// ---------------------------------------------------------------------------------------------

fn scratch_root() -> PathBuf {
    if let Some(root) = std::env::var_os("SLIPFORK_TEST_ROOT") {
        return PathBuf::from(root);
    }
    let home = std::env::var_os("HOME")
        .expect("fail closed: HOME is unset; export SLIPFORK_TEST_ROOT=<btrfs dir>");
    PathBuf::from(home).join(".cache/slipfork/tests")
}

fn live_run_root(prefix: &str) -> PathBuf {
    let scratch = scratch_root();
    assert!(
        !scratch.starts_with("/tmp"),
        "fail closed: `{}` is RAM-backed tmpfs and has no Btrfs ioctls.\nnext: set SLIPFORK_TEST_ROOT to a Btrfs directory such as ~/.cache/slipfork/tests or /var/tmp/slipfork",
        scratch.display()
    );
    fs::create_dir_all(&scratch).expect("create the Btrfs scratch root");
    match is_btrfs_path(&scratch) {
        Ok(true) => {}
        Ok(false) => panic!(
            "fail closed: `{}` is not on Btrfs (BTRFS_SUPER_MAGIC 0x9123683E missing).\nnext: run on a Btrfs host or export SLIPFORK_TEST_ROOT=<btrfs dir>; {MOUNT_REMEDY}",
            scratch.display()
        ),
        Err(error) => panic!(
            "fail closed: probing `{}` failed: {error}\nnext: {MOUNT_REMEDY}",
            scratch.display()
        ),
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock reads before the epoch")
        .as_nanos();
    let run = scratch.join(format!("{prefix}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&run).expect("create the registry run root");
    run
}

fn require_crun() {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path)
        .map(|directory| directory.join("crun"))
        .find(|candidate| candidate.is_file());
    assert!(
        found.is_some(),
        "fail closed: `crun` is missing, so `ImageLab::step_host` cannot resolve the live step host.\nnext: install crun (for example `apt install crun`) and rerun the live gate"
    );
}

fn unique_nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("{}-{nanos}", std::process::id())
}

#[test]
fn private_registry_login_pull_and_copy_from_build_never_leak_the_credential() {
    require_crun();
    let nonce = unique_nonce();
    let registry = Registry::start(&nonce);
    let lab = Lab::new("registry-live");
    let base = registry.reference("private/base");
    let tools = registry.reference("private/tools");
    lab.track_reference(&base);
    lab.track_reference(&tools);

    fs::write(
        lab.project.join("Forkfile"),
        "# forkfile: 0.1\nimage app . {\n  dockerfile Dockerfile\n}\n",
    )
    .expect("write the Forkfile");
    fs::write(
        lab.project.join("Dockerfile"),
        format!("FROM {base}\nCOPY --from={tools} /marker /marker\n"),
    )
    .expect("write the Dockerfile");

    let mut transcripts: Vec<(&str, String)> = Vec::new();

    let login = lab.run(
        &[
            "docker",
            "login",
            &registry.addr,
            "--username",
            USER,
            "--password-stdin",
        ],
        Some(SECRET),
    );
    assert!(
        login.status.success(),
        "docker login failed: {}",
        transcript(&login)
    );
    transcripts.push(("docker login", transcript(&login)));

    let store = lab.config.join("slipfork/registries.json");
    let mode = fs::metadata(&store)
        .expect("login writes the credential store")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "the live credential store is owner-only");
    let stored = fs::read(&store).expect("read the credential store");
    assert!(
        contains(&stored, SECRET.as_bytes()),
        "the owner-only store must contain the credential it owns"
    );

    let pull = lab.run(&["docker", "pull", &base, "--json"], None);
    assert!(
        pull.status.success(),
        "docker pull failed: {}",
        transcript(&pull)
    );
    let pull_text = String::from_utf8_lossy(&pull.stdout).into_owned();
    let pulled = pull_text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|value| value.get("rootfs").is_some())
        .unwrap_or_else(|| panic!("docker pull --json must end with its report: {pull_text}"));
    lab.track_sealed(Path::new(
        pulled["rootfs"]
            .as_str()
            .expect("the pull report carries its sealed rootfs"),
    ));
    transcripts.push(("docker pull", transcript(&pull)));

    let build = lab.run(&["docker", "build", "app", "--json"], None);
    assert!(
        build.status.success(),
        "docker build failed: {}",
        transcript(&build)
    );
    let build_text = String::from_utf8_lossy(&build.stdout).into_owned();
    assert!(
        !build_text.contains('\u{1b}'),
        "docker build --json must emit zero ANSI: {build_text:?}"
    );
    let report = build_text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|value| value.get("rootfs").is_some())
        .unwrap_or_else(|| {
            panic!("docker build --json must end with its report object: {build_text}")
        });
    let image_id = report["image_id"]
        .as_str()
        .expect("the build report carries an image id");
    assert!(
        image_id.starts_with("sha256:") && image_id.len() > "sha256:".len(),
        "the build must print a real image id: {image_id}"
    );
    let rootfs = PathBuf::from(
        report["rootfs"]
            .as_str()
            .expect("the build report carries its sealed rootfs"),
    );
    assert!(
        rootfs.is_dir(),
        "the sealed rootfs exists: {}",
        rootfs.display()
    );
    lab.track_sealed(&rootfs);
    let marker = fs::read(rootfs.join("marker")).expect("COPY --from carries /marker");
    assert_eq!(marker, format!("marker-{nonce}\n").as_bytes());
    let os_release = fs::read_to_string(rootfs.join("etc/os-release"))
        .expect("the private base layer carries /etc/os-release");
    assert!(
        os_release.contains(&nonce),
        "the built rootfs must come from this run's base image: {os_release}"
    );
    transcripts.push(("docker build", transcript(&build)));

    // The runtime cache contract: a warm rebuild is all hits, `--no-cache` re-executes and
    // replaces the same-key step (so the content key, hence the id, is unchanged), and the
    // following warm build is cached again.
    let report_of = |output: &Output| -> Value {
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            !text.contains('\u{1b}'),
            "docker build --json must emit zero ANSI: {text:?}"
        );
        text.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|value| value.get("rootfs").is_some())
            .unwrap_or_else(|| panic!("docker build --json must end with its report: {text}"))
    };
    let warm_run = lab.run(&["docker", "build", "app", "--json"], None);
    assert!(
        warm_run.status.success(),
        "the warm rebuild failed: {}",
        transcript(&warm_run)
    );
    let warm = report_of(&warm_run);
    assert_eq!(
        warm["cache_misses"], 0,
        "a warm rebuild must serve every step from the sealed cache: {warm}"
    );
    let cold_run = lab.run(&["docker", "build", "app", "--no-cache", "--json"], None);
    assert!(
        cold_run.status.success(),
        "`docker build --no-cache` failed: {}",
        transcript(&cold_run)
    );
    let cold = report_of(&cold_run);
    assert_eq!(
        cold["no_cache"], true,
        "the report carries the flag: {cold}"
    );
    assert!(
        cold["cache_misses"]
            .as_u64()
            .is_some_and(|misses| misses > 0),
        "`--no-cache` must re-execute the sealed steps: {cold}"
    );
    assert_eq!(
        cold["image_id"], report["image_id"],
        "the content key is identical, so `--no-cache` must not mint a new image id: {cold}"
    );
    let rewarm_run = lab.run(&["docker", "build", "app", "--json"], None);
    assert!(
        rewarm_run.status.success(),
        "the build after `--no-cache` failed: {}",
        transcript(&rewarm_run)
    );
    let rewarm = report_of(&rewarm_run);
    assert_eq!(
        rewarm["cache_misses"], 0,
        "the cold run must replace the canonical same-key step so the next build is cached: {rewarm}"
    );

    let images = lab.run(&["docker", "images", "--json"], None);
    assert!(
        images.status.success(),
        "docker images --json failed: {}",
        transcript(&images)
    );
    let rows: Value =
        serde_json::from_slice(&images.stdout).expect("docker images --json is one array");
    let rows = rows.as_array().expect("docker images --json is an array");
    assert!(
        rows.iter().any(|row| {
            row["source"] == "pull"
                && row["reference"]
                    .as_str()
                    .is_some_and(|reference| reference.ends_with("/private/base:latest"))
        }),
        "docker images must list the pulled private base: {rows:?}"
    );
    assert!(
        rows.iter().any(|row| {
            row["source"] == "build" && row["component"] == "app" && row["image_id"] == image_id
        }),
        "docker images must list the built component: {rows:?}"
    );
    transcripts.push(("docker images", transcript(&images)));

    {
        let state = registry.state.lock().expect("lock the private registry");
        for scope in [
            "repository:private/base:pull",
            "repository:private/tools:pull",
        ] {
            assert!(
                state
                    .token_scopes
                    .iter()
                    .flatten()
                    .any(|minted| minted == scope),
                "the token endpoint must mint `{scope}`; saw {:?}",
                state.token_scopes
            );
        }
        assert!(
            state
                .bearer_paths
                .iter()
                .any(|path| path.starts_with("/v2/private/base/")),
            "base blobs/manifests require the bearer token: {:?}",
            state.bearer_paths
        );
        assert!(
            state
                .bearer_paths
                .iter()
                .any(|path| path.starts_with("/v2/private/tools/")),
            "tools blobs/manifests require the bearer token: {:?}",
            state.bearer_paths
        );
        assert!(
            state
                .unauthorized
                .iter()
                .any(|path| path.starts_with("/v2/private/")),
            "the first private request is challenged before the token is minted"
        );
    }

    for (label, text) in &transcripts {
        assert!(
            !text.contains(SECRET),
            "the registry credential leaked into {label}: {text}"
        );
    }
    assert_no_secret_under(&rootfs, SECRET.as_bytes());
    lab.daemons.0.assert_none_left();
}
