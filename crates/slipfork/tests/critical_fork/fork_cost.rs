//! The fork's cost is a CoW snapshot, not a copy: it does not grow with the checkout.
//!
//! `slipfork fork` reports `snapshot_ms`, a wall-clock number that includes one whole-filesystem
//! `syncfs` (`specs/02` quotes a quiet median of ~230ms). A loaded CI runner stretches it without
//! the snapshot itself changing, so a wall-clock gate flakes. What is deterministic is that every
//! fork is a Btrfs subvolume (a copy-on-write snapshot, not a copy) whose payload extents are
//! shared with its parent, and that a checkout about 128x larger costs at most 10x as much, with a
//! 25 ms floor on the small side. The real engine and real ioctls run here
//! (no daemon, no pods), small and large forks interleaved so host load hits both alike.

use super::*;

const FILE_BYTES: usize = 128 * 1024;
const SMALL_FILES: usize = 16;
const LARGE_FILES: usize = 2048;
const ROUNDS: usize = 5;
/// The copy-rejection guard is the subvolume check plus the FIEMAP all-extents-shared assertion in
/// `fork_once`. This ratio is a secondary, load-robust check that the cost does not grow with the
/// checkout: a copy of the large one would cost about `LARGE_FILES / SMALL_FILES` (128) times the
/// small one, a snapshot about 1. Ten times sits far from both.
const MAX_RATIO: u32 = 10;
/// Below this a `syncfs` plus one snapshot commit is timer noise, so a tiny small-side minimum
/// cannot make the ratio meaningless.
const FLOOR: Duration = Duration::from_millis(25);
const _: () = assert!(LARGE_FILES / SMALL_FILES >= 100);

/// One scratch project (a Btrfs subvolume) and its world, sized by its file count.
struct Checkout {
    engine: BtrfsEngine,
    project: PathBuf,
    world: WorldName,
}

impl Checkout {
    fn new(run: &Path, store_root: &Path, name: &str, files: usize) -> Self {
        let engine = BtrfsEngine::new(StoreLayout::at(store_root));
        let project = run.join(name);
        engine
            .create_subvolume(&project)
            .expect("create the scratch project subvolume");
        let mut state = 0x9E37_79B9_7F4A_7C15_u64 ^ u64::try_from(files).expect("fits u64");
        for index in 0..files {
            let directory = project.join(format!("pkg-{:02}", index % 32));
            fs::create_dir_all(&directory).expect("create a payload directory");
            // Incompressible bytes: a compressing mount must not shrink the payload.
            let payload: Vec<u8> = (0..FILE_BYTES)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    state.to_le_bytes()[0]
                })
                .collect();
            fs::write(directory.join(format!("blob-{index}.bin")), payload)
                .expect("write a payload file");
        }
        let world = WorldName::parse(name).expect("valid world name");
        engine.create_world(&world).expect("create the world");
        // The payload is clean before the clock starts: a fork pays for the snapshot, not for the
        // writeback of the files that built the fixture.
        engine.flush_store().expect("flush the payload");
        Self {
            engine,
            project,
            world,
        }
    }

    /// One timed fork, proven to be a snapshot of this checkout, then dropped.
    fn fork_once(&self, round: usize) -> Duration {
        let fork = ForkName::parse(&format!("cost-{round}")).expect("valid fork name");
        let started = Instant::now();
        let paths = self
            .engine
            .fork(&self.project, &self.world, &fork)
            .expect("fork the scratch checkout");
        let took = started.elapsed();
        for (label, path) in [("project", &paths.project), ("world", &paths.world)] {
            assert!(
                is_subvolume_path(path)
                    .unwrap_or_else(|error| panic!("probe {}: {error}", path.display())),
                "the fork {label} must be a Btrfs subvolume, not a copy: {}",
                path.display()
            );
        }
        // Every extent of a payload file is still the parent's: shared, nothing was copied.
        let payload = paths.project.join("pkg-00/blob-0.bin");
        let (shared, total) = extents_shared(&payload);
        assert_eq!(
            shared,
            total,
            "the forked checkout must share every extent with its parent (CoW, not a copy): {}",
            payload.display()
        );
        self.engine
            .drop_fork(&self.project, &self.world, &fork, Dirtiness::Clean, true)
            .expect("drop the scratch fork");
        // The drop leaves 2048 extent references as deferred work: settle it here, outside the
        // timed window, so it cannot land inside the next timed fork.
        self.engine.flush_store().expect("flush after the drop");
        took
    }
}

/// `FS_IOC_FIEMAP` (`_IOWR('f', 11, struct fiemap)`) and its `FIEMAP_EXTENT_SHARED` flag.
const FS_IOC_FIEMAP: u64 = 0xC020_660B;
const FIEMAP_EXTENT_SHARED: u32 = 0x2000;
const FIEMAP_HEADER_WORDS: usize = 4;
const FIEMAP_EXTENT_WORDS: usize = 7;
const FIEMAP_MAX_EXTENTS: usize = 64;

/// `(shared, total)` physical extents of one file, as the kernel reports them to an unprivileged
/// caller: an extent is `shared` when another file (here, the parent's) references it too.
fn extents_shared(path: &Path) -> (usize, usize) {
    let file = fs::File::open(path).expect("open the payload file");
    let mut buffer = vec![0_u64; FIEMAP_HEADER_WORDS + FIEMAP_EXTENT_WORDS * FIEMAP_MAX_EXTENTS];
    buffer[1] = u64::MAX;
    // Little-endian header words: `start`, `length`, `flags | mapped_extents << 32`, and
    // `extent_count | reserved << 32`.
    buffer[3] = u64::try_from(FIEMAP_MAX_EXTENTS).expect("fits u64");
    // SAFETY: the descriptor is live and `buffer` is a writable `struct fiemap` followed by room
    // for `FIEMAP_MAX_EXTENTS` `struct fiemap_extent`, as `fm_extent_count` declares.
    let status = unsafe {
        libc::ioctl(
            std::os::fd::AsRawFd::as_raw_fd(&file),
            FS_IOC_FIEMAP as _,
            buffer.as_mut_ptr(),
        )
    };
    assert_eq!(
        status,
        0,
        "FS_IOC_FIEMAP {}: {}",
        path.display(),
        std::io::Error::last_os_error()
    );
    let mapped = usize::try_from(buffer[2] >> 32).expect("mapped extents fit usize");
    assert!(mapped > 0, "{} has no extents", path.display());
    let shared = (0..mapped)
        .filter(|extent| {
            // `fe_flags` is the low half of the extent's sixth word.
            let flags = buffer[FIEMAP_HEADER_WORDS + extent * FIEMAP_EXTENT_WORDS + 5] as u32;
            flags & FIEMAP_EXTENT_SHARED != 0
        })
        .count();
    (shared, mapped)
}

/// Reaps both scratch worlds and every nested subvolume, on every exit path.
struct Scratch {
    run: PathBuf,
    store_root: PathBuf,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let engine = BtrfsEngine::new(StoreLayout::at(&self.store_root));
        for name in ["cost-small", "cost-large"] {
            if let Ok(world) = WorldName::parse(name) {
                let _ = engine.drop_world(&world);
            }
        }
        let mut subvolumes = Vec::new();
        collect_subvolumes(&self.run, &mut subvolumes);
        subvolumes.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
        for subvolume in subvolumes {
            let _ = engine.destroy(&subvolume, Dirtiness::Clean, true);
        }
        let _ = fs::remove_dir_all(&self.run);
    }
}

pub(super) fn body() {
    let _guard = LAB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let run = live_lab::live_run_root("fork-cost");
    let store_root = mount_store_for(&run);
    let _scratch = Scratch {
        run: run.to_path_buf(),
        store_root: store_root.clone(),
    };
    let small = Checkout::new(&run, &store_root, "cost-small", SMALL_FILES);
    let large = Checkout::new(&run, &store_root, "cost-large", LARGE_FILES);
    // Warm-up pair: the first snapshot on a fresh store pays one-off metadata allocation.
    let _ = (small.fork_once(0), large.fork_once(0));
    let (mut small_samples, mut large_samples) = (Vec::new(), Vec::new());
    for round in 1..=ROUNDS {
        // Alternate who forks first, so neither checkout always follows the other's drop.
        if round % 2 == 0 {
            small_samples.push(small.fork_once(round));
            large_samples.push(large.fork_once(round));
        } else {
            large_samples.push(large.fork_once(round));
            small_samples.push(small.fork_once(round));
        }
    }
    // The minimum is the fork's own cost; load only ever adds to it.
    let small_best = *small_samples.iter().min().expect("small samples");
    let large_best = *large_samples.iter().min().expect("large samples");
    println!(
        "fork cost: {SMALL_FILES} files best {small_best:?} {small_samples:?}; \
         {LARGE_FILES} files best {large_best:?} {large_samples:?}"
    );
    assert!(
        large_best <= small_best.max(FLOOR) * MAX_RATIO,
        "forking a {}x larger checkout must stay the same order of magnitude: a snapshot, not a \
         copy (small {small_samples:?}, large {large_samples:?})",
        LARGE_FILES / SMALL_FILES
    );
}
