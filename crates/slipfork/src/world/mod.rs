//! `up`, `down`, and `restart`: the composition-root half of one world.
//!
//! `up` spawns a detached copy of this same binary in the hidden supervisor mode. That process
//! builds the constructor-injected tree, boots the world through `WorldSupervisor`, streams typed
//! `BootEvent`s back over its stdout, then waits for the world init to exit. The init owns the one
//! `<pods>/control.sock` plane that `down`/`restart` speak to through a typed client.

mod emit;
pub(crate) mod features;
mod fork;
mod gc;
mod heads;
mod host;
mod init;
mod inputs;
pub(crate) mod oneoff;
pub(crate) mod owned;
pub(crate) mod owners;
mod project;
mod runtime;

pub(crate) use runtime::{RecycledReady, pod_readiness};
mod supervise;
mod target;
mod up;

pub(crate) use heads::{HEADS_VERSION, ImageHead, WorldHeads};
pub(crate) use host::HostEnv;
pub(crate) use inputs::{INGRESS_SCHEME, build_args, image_inputs};
pub(crate) use project::{NO_PROJECT_NEXT, no_project_message};
pub(crate) use runtime::capture::RunTarget;
pub(crate) use runtime::frames::{ADOPTION_NOTE, StepPin, log_frame, note_frame, step_frame};
pub(crate) use runtime::notes::RunNotes;
pub(crate) use runtime::{node_envs_ready, uv_envs_ready};
pub(crate) use target::{TargetError, Targets};

use std::path::{Path, PathBuf};

use serde_json::Value;
use slipfork_forkfile::FeatureEdit;
use slipfork_world::{ForkLedger, HeldFolder, PROJECT_STATE_DIR, WorldName};

/// Step wall time in whole milliseconds, clamped for a pathological clock jump.
pub(crate) fn elapsed_ms(started: std::time::Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Parsed `slipfork up [target] [-F ...] [--no-default-features]` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpArgs {
    /// Emit the supervisor's typed events as NDJSON.
    pub json: bool,
    /// World, fork, or `.forks/<name>` to boot; `None` means the project.
    pub target: Option<String>,
    /// Feature edits typed on this invocation; empty means "use the persisted file".
    pub features: Vec<FeatureEdit>,
    /// Start from an empty base instead of the built-in `dev` default.
    pub no_default_features: bool,
    /// Ignore sealed image and step caches for this run, forcing a full rebuild.
    pub no_cache: bool,
    /// `-v`: add the grey (`meta`) `runtime:` plumbing row between a boot verdict and its `next:`.
    pub verbose: bool,
}

/// Parsed `slipfork down [target]` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownArgs {
    /// World or fork to stop; `None` means the project's world.
    pub target: Option<String>,
    /// Emit `{"stopped": true}` instead of the human line.
    pub json: bool,
}

/// Parsed `slipfork restart [target] [-s service]` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartArgs {
    /// Service, world, or fork to restart; `None` means every service of the project's world.
    pub target: Option<String>,
    /// Service id to restart; an explicit `-s` always wins over a positional target.
    pub service: Option<String>,
    /// Emit `{"restarted": n}` instead of the human line.
    pub json: bool,
    /// `-v`: show engine narration and runtime plumbing rows.
    pub verbose: bool,
}

/// Parsed `slipfork fork [name]` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForkArgs {
    /// Fork name; defaults to the checkout's current git branch.
    pub name: Option<String>,
    /// Emit `{"fork","world","project","url","elapsed_ms","snapshot_ms"}` instead of the summary.
    pub json: bool,
    /// Feature edits to apply on top of the fork's inherited `.slipfork/features.json`.
    pub features: Vec<FeatureEdit>,
    /// Start the fork from an empty feature base instead of the inherited configuration.
    pub no_default_features: bool,
    /// `-v`: add the grey (`meta`) `runtime:` plumbing row between a boot verdict and its `next:`.
    pub verbose: bool,
    /// Identities given with `--as`, in the order typed; the daemon validates and freezes them.
    pub identities: Vec<String>,
}

/// Parsed `slipfork gc [--dry-run]` arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GcArgs {
    /// List what would be deleted and change nothing.
    pub dry_run: bool,
    /// Emit the daemon's reply object instead of the human report.
    pub json: bool,
}

/// Parsed `slipfork drop <name> [-f]` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropArgs {
    /// Fork to stop and delete.
    pub name: String,
    /// Discard uncommitted changes in the fork checkout.
    pub force: bool,
    /// Emit `{"dropped","elapsed_ms"}` instead of the summary line.
    pub json: bool,
}

/// Parsed hidden `slipfork __supervise` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuperviseArgs {
    /// Project root the supervisor was spawned for.
    pub project: PathBuf,
    /// Validated world name.
    pub world: String,
    /// The daemon-sealed `WorldHeads` file this boot reads.
    pub heads: PathBuf,
    /// The world's recorded store; absent means the project's mount-derived store.
    pub store: Option<PathBuf>,
    /// Ignore the trusted world stamp for this boot.
    pub no_cache: bool,
    /// The lock plan file the daemon wrote for this fork; absent locks nothing.
    pub locks: Option<PathBuf>,
}

impl SuperviseArgs {
    /// Parses the hidden `__supervise` argv contract from `/proc/<pid>/cmdline`.
    ///
    /// `argv[0]` is the binary and `argv[1]` must be `__supervise`; `--project`, `--name`, and
    /// `--heads` are required, `--store` and `--no-cache` optional. An unknown flag, a missing
    /// value, or an invalid world name proves this is not a Slipfork supervisor.
    pub(crate) fn from_cmdline(argv: &[std::ffi::OsString]) -> Option<Self> {
        let mut argv = argv.iter();
        argv.next()?;
        if argv.next()?.to_str()? != "__supervise" {
            return None;
        }
        let (mut project, mut world, mut heads, mut store) = (None, None, None, None);
        let (mut locks, mut no_cache) = (None, false);
        while let Some(arg) = argv.next() {
            match arg.to_str()? {
                "--project" => project = Some(PathBuf::from(argv.next()?)),
                "--name" => world = Some(argv.next()?.to_str()?.to_owned()),
                "--heads" => heads = Some(PathBuf::from(argv.next()?)),
                "--store" => store = Some(PathBuf::from(argv.next()?)),
                "--locks" => locks = Some(PathBuf::from(argv.next()?)),
                "--no-cache" => no_cache = true,
                _ => return None,
            }
        }
        let world = world?;
        slipfork_world::WorldName::parse(&world).ok()?;
        Some(Self {
            project: project?,
            world,
            heads: heads?,
            store,
            no_cache,
            locks,
        })
    }
}

/// The one owner of "what world is this checkout": the `ForkLedger` row keyed by its path.
///
/// Identity resolution order is a requested name, then the ledger row whose `checkout_path` is
/// this project (root or fork), then the canonical `<fork>--<parent>` id of a `.forks/<fork>`
/// checkout, then the directory's RFC 1123 slug. `.slipfork/world.json` is never consulted: the
/// ledger owns identity, and a stale record is settled (removed) whenever it is found.
pub(crate) struct WorldIdentities<'a> {
    borrowed: Option<&'a ForkLedger>,
    owned: Option<ForkLedger>,
}

impl<'a> WorldIdentities<'a> {
    /// Injects the ledger a caller holds; `None` is a daemonless reader with no row to consult.
    #[must_use]
    pub(crate) fn new(ledger: Option<&'a ForkLedger>) -> Self {
        Self {
            borrowed: ledger,
            owned: None,
        }
    }

    /// Opens `<state_dir>/state.db` once, so a real ledger error never means "no row".
    ///
    /// An absent `state.db` still opens as an empty, readable ledger; a pending migration, a
    /// newer schema, or an unreadable database fails closed before any record is unlinked.
    pub(crate) fn open(state_dir: PathBuf) -> Result<Self, String> {
        let ledger = ForkLedger::open_reader(state_dir).map_err(|error| error.to_string())?;
        Ok(Self {
            borrowed: None,
            owned: Some(ledger),
        })
    }

    /// The ledger this resolver reads, borrowed or owned.
    pub(crate) fn ledger(&self) -> Option<&ForkLedger> {
        self.borrowed.or(self.owned.as_ref())
    }

    /// Resolves `project`'s world id, then settles any legacy `.slipfork/world.json` record.
    ///
    /// # Errors
    ///
    /// Fails with one line plus `next: rm .slipfork/world.json` when a stale record names a world
    /// other than the ledger's row, so neither identity is silently preferred.
    pub(crate) fn name(
        &self,
        project: &Path,
        requested: Option<&str>,
    ) -> Result<WorldName, String> {
        let (world, registered) = self.resolve(project, requested)?;
        settle_record(project, registered.as_ref())?;
        Ok(world)
    }

    fn resolve(
        &self,
        project: &Path,
        requested: Option<&str>,
    ) -> Result<(WorldName, Option<WorldName>), String> {
        let registered = self.registered(project)?;
        if let Some(name) = requested {
            let world = WorldName::parse(name).map_err(|error| error.to_string())?;
            return Ok((world, registered));
        }
        if let Some(world) = registered.clone() {
            return Ok((world.clone(), Some(world)));
        }
        if let Some((parent, fork)) = slipfork_world::fork_checkout(project) {
            let parent_world = self.resolve(&parent, None)?.0;
            return Ok((
                slipfork_world::StoreLayout::fork_world_name(&parent_world, &fork),
                None,
            ));
        }
        let directory = project
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("world");
        let raw = slipfork_forkfile::DnsLabel::slug(directory)
            .map_err(|error| error.message(directory))?;
        Ok((
            WorldName::parse(&raw).map_err(|error| error.to_string())?,
            None,
        ))
    }

    /// The world name on this checkout's ledger row, root or fork; `None` before registration.
    fn registered(&self, project: &Path) -> Result<Option<WorldName>, String> {
        let Some(ledger) = self.ledger() else {
            return Ok(None);
        };
        let rows = ledger.list().map_err(|error| error.to_string())?;
        let Some(row) = rows
            .worlds
            .into_iter()
            .find(|row| row.checkout_path == project)
        else {
            return Ok(None);
        };
        WorldName::parse(&row.world_name)
            .map(Some)
            .map_err(|error| error.to_string())
    }
}

/// The legacy record inside the project's state folder; never read as identity.
const LEGACY_RECORD: &str = "world.json";

/// Settles a stale `.slipfork/world.json` against the ledger that now owns identity.
///
/// A fresh registration (`registered == None`) ignores and silently removes the record. Once a
/// ledger row exists, a record naming a different world fails closed with one line and one
/// `next: rm .slipfork/world.json`; a matching record is removed because the row is the only owner.
fn settle_record(project: &Path, registered: Option<&WorldName>) -> Result<(), String> {
    let Ok(state) =
        HeldFolder::open(project).and_then(|project| project.folder(Path::new(PROJECT_STATE_DIR)))
    else {
        return Ok(());
    };
    let recorded = state
        .read_text(Path::new(LEGACY_RECORD))
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|value| value.get("world")?.as_str().map(str::to_owned))
        .and_then(|world| WorldName::parse(&world).ok());
    if let (Some(recorded), Some(registered)) = (recorded.as_ref(), registered)
        && recorded != registered
    {
        return Err(format!(
            "`.slipfork/world.json` names world `{recorded}`, but this checkout is registered as `{registered}`\nnext: rm .slipfork/world.json"
        ));
    }
    let _ = state.remove(LEGACY_RECORD);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn legacy_record(project: &Path) -> PathBuf {
        project.join(PROJECT_STATE_DIR).join(LEGACY_RECORD)
    }

    fn temp(prefix: &str) -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory")
    }

    fn legacy(project: &Path, world: &str) {
        fs::create_dir_all(project.join(".slipfork")).expect("create .slipfork");
        fs::write(
            legacy_record(project),
            format!(
                "{{\"world\":\"{world}\",\"socket\":\"/run/s\",\"project\":\"{}\",\"pid\":1}}",
                project.display()
            ),
        )
        .expect("write world.json");
    }

    /// Identity comes from the request, the `.forks` layout, or the slug — never the old record.
    #[test]
    fn name_ignores_the_legacy_record_and_removes_it() {
        let root = temp("slipfork-world-name");
        let identities = WorldIdentities::new(None);

        let plain = root.path().join("plainworld");
        fs::create_dir_all(&plain).expect("create plain project");
        assert_eq!(
            identities.name(&plain, None).expect("slug").as_str(),
            "plainworld",
            "an unregistered project falls back to its directory slug"
        );
        assert_eq!(
            identities
                .name(&plain, Some("explicit"))
                .expect("requested")
                .as_str(),
            "explicit",
            "an explicit requested name always wins"
        );

        let stale = root.path().join("demo");
        fs::create_dir_all(&stale).expect("create recorded project");
        legacy(&stale, "feat-auth--demo");
        assert_eq!(
            identities.name(&stale, None).expect("slug").as_str(),
            "demo",
            "a stale record never beats the directory slug"
        );
        assert!(
            !legacy_record(&stale).exists(),
            "a fresh registration removes the stale record silently"
        );

        let parent = root.path().join("app");
        fs::create_dir_all(&parent).expect("create fork parent");
        let fork = parent.join(".forks").join("feat-auth");
        fs::create_dir_all(&fork).expect("create fork checkout");
        assert_eq!(
            identities.name(&fork, None).expect("fork layout").as_str(),
            "feat-auth--app",
            "a fork checkout uses the canonical <fork>--<parent> id"
        );
        legacy(&fork, "chosen--app");
        assert_eq!(
            identities.name(&fork, None).expect("fork layout").as_str(),
            "feat-auth--app",
            "a fork's stale record never renames the canonical layout id"
        );
        assert!(!legacy_record(&fork).exists());
    }

    /// Once a ledger row exists, a disagreeing record fails closed and is never deleted.
    #[test]
    fn settle_record_fails_closed_on_a_disagreement_and_drops_a_match() {
        let root = temp("slipfork-world-settle");
        let project = root.path().join("demo");
        fs::create_dir_all(&project).expect("create project");
        let registered = WorldName::parse("demo").expect("valid world name");

        legacy(&project, "other--demo");
        let error = settle_record(&project, Some(&registered)).expect_err("conflict must fail");
        assert_eq!(
            error.lines().count(),
            2,
            "a conflict is exactly one line plus one remedy: {error:?}"
        );
        assert!(
            error.starts_with("`.slipfork/world.json` names world `other--demo`"),
            "the verdict names the stale record: {error:?}"
        );
        assert!(
            error.ends_with("next: rm .slipfork/world.json"),
            "the one remedy clears the stale record: {error:?}"
        );
        assert!(
            legacy_record(&project).is_file(),
            "a conflict never deletes the evidence"
        );

        legacy(&project, "demo");
        settle_record(&project, Some(&registered)).expect("a matching record settles");
        assert!(
            !legacy_record(&project).exists(),
            "the ledger row now owns identity, so the record is removed"
        );
    }

    /// A corrupt record names no world, so it is ignored and removed without an error.
    #[test]
    fn corrupt_legacy_record_is_ignored_and_removed() {
        let root = temp("slipfork-world-corrupt");
        let project = root.path().join("demo");
        fs::create_dir_all(project.join(".slipfork")).expect("create .slipfork");
        fs::write(legacy_record(&project), "not json at all").expect("write the corrupt record");

        let identities = WorldIdentities::new(None);
        assert_eq!(
            identities.name(&project, None).expect("slug").as_str(),
            "demo",
            "an unparseable record never blocks the path-derived slug"
        );
        assert!(
            !legacy_record(&project).exists(),
            "an unparseable record is removed with no error"
        );
    }
}
