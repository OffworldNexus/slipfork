//! Btrfs subvolumes, CoW snapshots, per-world namespaces, and `crun` pods.
//!
//! [`BtrfsEngine`] is the real adapter behind the [`WorldEngine`] port from
//! `specs/03-under-the-hood.md` §5; [`WorldSupervisor`] owns one unprivileged
//! user/net/ipc/pid world namespace and launches every service as a `crun` pod inside it. Every
//! root is injected by the caller: this crate never reads the environment, caches no global state,
//! and never guesses a mount point.
//!
//! ```no_run
//! use std::path::PathBuf;
//!
//! use slipfork_world::{BtrfsEngine, StoreLayout, WorldEngine};
//!
//! # fn main() -> slipfork_world::Result<()> {
//! let engine = BtrfsEngine::new(StoreLayout::at(PathBuf::from("/mnt/btrfs/.slipfork-store")));
//! engine.ensure_store()?;
//! # Ok(())
//! # }
//! ```

#![deny(unsafe_code)]

pub mod boot;
#[allow(unsafe_code)]
mod btrfs;
mod checkout;
pub mod control;
mod engine;
mod error;
#[allow(unsafe_code)]
pub mod fdpass;
#[allow(unsafe_code)]
pub mod identity;
mod layout;
pub mod ledger;
mod log_store;
pub mod namespaces;
mod pod;
mod pod_env;
pub mod pod_log;
mod port;
#[allow(unsafe_code)]
mod reap;
mod resources;
pub mod run_log;
#[allow(unsafe_code)]
mod runtime_dir;
mod secure_file;
pub mod snapshot;
#[allow(unsafe_code)]
mod supervisor;

pub use boot::{
    BootEvent, BootFailure, BootGraph, BootKind, BootScheduler, BootState, BootStep, EpochState,
    EventSink, FailedHook, HookPhase, ImageNode, ImagePaths, PG_STAMP_FILE, PlanRow, ResourceNode,
    ServiceHealth, ServiceNode, SlotsErrno, StampStore, StepExecutor, StepOutcome, StepStamp,
    WORLD_STAMP_FILE, WorldPlan, WorldStamp, WorldStampStore, classify_service, epoch_for,
    plan_epoch, step_digest, world_plan, world_plan_with, write_pg_checkpoint,
    write_pg_checkpoints,
};
pub use btrfs::{is_btrfs_path, is_subvolume_path};

/// Kernel Btrfs UAPI pins: ioctl request words and ABI struct layouts.
///
/// Exported so the lab can assert the exact `linux/ioctl.h` encoding and struct offsets on any
/// host, without depending on `<linux/btrfs.h>` being installed.
pub mod uapi {
    pub use crate::btrfs::ioctls::{
        FS_INFO, FsInfoArgs, IOC_READ, IOC_WRITE, SNAP_CREATE_V2, SNAP_DESTROY_V2, SUBVOL_CREATE,
        SUBVOL_GETFLAGS, SUBVOL_SETFLAGS, VolArgs, VolArgsV2, request,
    };
}
pub use checkout::{LockPlan, MAX_SINGLE_LOCKS, PlanNotice, VIEW_DIR, copy_checkout, point_hooks};
pub use control::{
    ControlError, FrameLines, InitFrame, OutputKind, PROTOCOL_VERSION, Request, S3BucketSpec,
    S3WorldConfig, Stream, configure_s3, decode_init_frame, decode_request, encode, launch_pod,
    list_pods, run_once,
};
pub use engine::{BtrfsEngine, DropFault};
pub use error::{Error, NameKind, Result};
pub use fdpass::{PAYLOAD_CAP, recv_fd, send_fd};
pub use identity::{Account, Identity, IdentityError};
pub use layout::{
    CONTEXT_REMEDY, ContextRefusal, FORKS_DIR, ForkDir, ForkName, HeldEntry, HeldFolder, HeldKind,
    PODS_DIR, PROJECT_EXCLUDES, PROJECT_STATE_DIR, ProjectScope, STORE_DIR, StoreLayout, WorldName,
    checkout_chain, fork_checkout, fork_checkouts, fork_under, fork_world_id, leaves_folder,
    project_dir, project_root, read_project_forkfile, remove_empty_forks_dir,
};
pub use ledger::{
    Access, ChainEntry, ConvergeAction, ConvergeInput, ForkLedger, ForkRequest, ForkRow,
    LeaseState, LedgerError, LedgerResult, LedgerRows, LiveFork, OrphanWorld, Resolved,
    RootRequest, StateDb, StatePaths, UnregisteredFork, UntrackedKind, WorldFacts, WorldRow,
    WorldState, plan_converge, resolve_target,
};
pub use log_store::{LogStore, RETAIN_RUNS};
pub use namespaces::{NAMESPACE_KINDS, NamespaceIdentity, NamespaceTable};
pub use pod::{
    Bind, BindSource, PodBundle, PodEnv, PodFile, PodHost, PodSpec, is_reusable_pod, write_bundle,
};
pub use pod::{checkout_folder, relative_path_string};
pub use pod_env::COLOUR_HINTS;
pub use pod_log::{CHUNK, DIVIDER_CLOSE, DIVIDER_OPEN, LogKind, LogLine, LogReader, LogSink};
pub use port::{Dirtiness, ForkPaths, WorldEngine};
pub use reap::{kill_group, kill_tree, reap_world_tree};
pub use resources::{
    DatabaseBootstrap, DatabaseFault, DatabaseName, ImageFacts, PGDATA, PgSeed, PostgresClone,
    PostgresLauncher, ResourceKind, S3Bucket, S3Credentials, S3Server, SeedSpec, ValkeyLauncher,
};
pub use runtime_dir::RuntimePods;
pub use snapshot::{
    BuildGraph, Cache, Facts, GC_GRACE_MS, GcOutcome, GcReport, KEY_DOMAIN, LEASE_FILE, Lease,
    LeaseEntry, Node, NodeKey, NodeKind, Observed, Parallelism, Pin, PublishOutcome,
    RECORD_VERSION, ReconcileFailed, Reconciled, SnapshotError, SnapshotResult, SnapshotSlot,
    SnapshotStore, gc_mark_set, normalize_canon,
};
pub use supervisor::{
    CheckoutPlan, PodStatus, WorldHost, WorldSupervisor, WorldTools, pod_statuses,
};
