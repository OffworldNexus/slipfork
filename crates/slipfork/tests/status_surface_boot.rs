//! Status surface: boot rows, the live boot pane, and the mountinfo parser.
#![recursion_limit = "256"]

#[path = "support/spawn.rs"]
mod spawn;

#[path = "support/status_surface.rs"]
mod support;
use support::*;

use std::path::{Path, PathBuf};
use std::time::Duration;

use slipfork::boot::{BarProgress, completed_row, outer_verb, pane_geometry, panel_line};
use slipfork::ui::elapsed_text;
use slipfork::ui::report::{Counter, Done, Outcome, Row};
use slipfork_world::LogStore;

#[test]
fn mountinfo_unescapes_octal_and_picks_the_longest_containing_mount() {
    const SAMPLE: &str = "\
29 1 253:1 / / rw,relatime shared:1 - ext4 /dev/vda1 rw
49 29 0:34 / /var/lib/slipfork rw,noatime shared:46 - btrfs /dev/sda rw,user_subvol_rm_allowed
50 29 0:35 / /var/lib/slipfork2 rw,noatime - btrfs /dev/sdb rw
55 29 0:41 / /mnt/my\\040drive\\134data rw,relatime - btrfs /dev/sdc rw
";
    let entries = slipfork::mounts::parse_mount_entries(SAMPLE);
    let mounts: Vec<PathBuf> = entries.iter().map(|entry| entry.point.clone()).collect();
    assert_eq!(
        mounts,
        vec![
            PathBuf::from("/"),
            PathBuf::from("/var/lib/slipfork"),
            PathBuf::from("/var/lib/slipfork2"),
            PathBuf::from(r"/mnt/my drive\data"),
        ]
    );
    let mount = |project: &str| slipfork::mounts::mount_for(&entries, Path::new(project));
    assert_eq!(
        mount("/var/lib/slipfork/t/fork-live-1/demo"),
        Path::new("/var/lib/slipfork")
    );
    assert_eq!(
        mount("/var/lib/slipfork2/demo"),
        Path::new("/var/lib/slipfork2"),
        "the nested mount must win over its parent"
    );
    assert_eq!(mount("/var/lib/slipfork-other/demo"), Path::new("/"));
    assert_eq!(
        mount(r"/mnt/my drive\data/app"),
        Path::new(r"/mnt/my drive\data"),
        "octal-unescaped mounts stay matchable"
    );

    let data_home = Path::new("/var/tmp/slipfork-data");
    assert_eq!(
        LogStore::root_for(
            &mounts,
            Path::new("/var/lib/slipfork-other/demo"),
            data_home,
            true
        ),
        data_home.join("slipfork/store"),
        "a `/`-rooted project resolves under data_home, never `/.slipfork-store`"
    );
    assert_eq!(
        LogStore::root_for(
            &mounts,
            Path::new("/var/lib/slipfork2/demo"),
            data_home,
            true
        ),
        PathBuf::from("/var/lib/slipfork2/.slipfork-store"),
        "a writable nested mount owns its own store"
    );
    assert_eq!(
        LogStore::root_for(
            &mounts,
            Path::new("/var/lib/slipfork2/demo"),
            data_home,
            false
        ),
        data_home.join("slipfork/store"),
        "a mount this user cannot write resolves under data_home"
    );
}

#[test]
fn every_boot_row_keeps_one_start_per_role_and_carries_its_plan_counter() {
    let long = format!("service-{}", "x".repeat(20));
    assert_eq!(long.chars().count(), 28);
    let rows = vec![
        Row::settled(
            Some(Counter { index: 1, total: 9 }),
            "pg",
            "db",
            Outcome::Ok(Done::Running),
            Some(7_300),
        ),
        Row::settled(
            Some(Counter { index: 2, total: 9 }),
            "image",
            "base",
            Outcome::Cached,
            Some(812),
        ),
        Row::settled(
            Some(Counter { index: 3, total: 9 }),
            "service",
            "api",
            Outcome::Ok(Done::Running),
            Some(3),
        ),
        Row::settled(
            Some(Counter { index: 4, total: 9 }),
            "service",
            "web",
            Outcome::Ok(Done::Running),
            Some(12),
        ),
        Row::settled(
            Some(Counter { index: 5, total: 9 }),
            "valkey",
            "cache",
            Outcome::Ok(Done::Running),
            Some(45),
        ),
        Row::settled(
            Some(Counter { index: 6, total: 9 }),
            "postgres",
            "pg",
            Outcome::Ok(Done::Running),
            Some(900),
        ),
        Row::settled(
            Some(Counter { index: 7, total: 9 }),
            "hook",
            "worker:pre-deploy",
            Outcome::Ok(Done::Declined),
            Some(1),
        ),
        Row::settled(
            Some(Counter { index: 8, total: 9 }),
            "service",
            &long,
            Outcome::Ok(Done::Running),
            Some(7_300),
        ),
        Row::settled(
            Some(Counter { index: 9, total: 9 }),
            "setup",
            "docs",
            Outcome::Ok(Done::Declined),
            Some(3),
        ),
    ];
    let total = rows.len();
    let widths = plan_widths(&rows.iter().collect::<Vec<_>>());
    let plain: Vec<String> = rows
        .iter()
        .map(|row| completed_row(row, &widths, slipfork::ui::report::Palette::new(false)))
        .collect();
    let styled: Vec<String> = rows
        .iter()
        .map(|row| completed_row(row, &widths, slipfork::ui::report::Palette::new(true)))
        .collect();

    for (index, row) in rows.iter().enumerate() {
        assert!(
            !plain[index].contains(ANSI),
            "row {index} is plain: {:?}",
            plain[index]
        );
        assert!(
            styled[index].contains(ANSI),
            "row {index} is styled: {:?}",
            styled[index]
        );
        let visible = console::strip_ansi_codes(&styled[index]).into_owned();
        assert_eq!(
            visible, plain[index],
            "row {index} styles without moving a cell"
        );
        let counter = format!("[{}/{total}]", index + 1);
        let verb = outer_verb(row.keyword.as_deref().expect("a planned keyword"));
        let name = row.target.as_deref().expect("a planned target");
        let state = row.state.plain();
        for line in [&plain[index], &visible] {
            assert!(line.contains(&counter), "missing `{counter}` on `{line}`");
            assert_eq!(
                column_start(line, verb),
                column_start(&plain[0], "pg"),
                "kind start drifts on `{line}`"
            );
            assert_eq!(
                column_start(line, name),
                column_start(&plain[1], "base"),
                "name start drifts on `{line}`"
            );
            assert_eq!(
                column_start(line, &state),
                column_start(&plain[1], "cached"),
                "state start drifts on `{line}`"
            );
        }
    }
    assert!(plain[8].contains("up to date"), "{:?}", plain[8]);
    assert!(plain[7].contains(&long), "{:?}", plain[7]);
}

#[test]
fn the_live_boot_pane_renders_exact_rows_and_bars() {
    let row = Row::settled(
        Some(Counter { index: 1, total: 3 }),
        "image",
        "base",
        Outcome::Cached,
        Some(420),
    );
    let widths = plan_widths(&[&row]);
    assert_eq!(
        completed_row(&row, &widths, slipfork::ui::report::Palette::new(true)),
        "\u{1b}[32m✓\u{1b}[0m \u{1b}[38;5;244m[1/3]\u{1b}[0m \u{1b}[35mimage\u{1b}[0m  \u{1b}[1mbase\u{1b}[0m  \u{1b}[32mcached\u{1b}[0m  \u{1b}[38;5;244m420ms\u{1b}[0m"
    );
    assert_eq!(
        completed_row(&row, &widths, slipfork::ui::report::Palette::new(false)),
        "✓ [1/3] image  base  cached  420ms"
    );
    assert!(
        !completed_row(&row, &widths, slipfork::ui::report::Palette::new(false)).contains(ANSI)
    );
    assert!(
        !completed_row(&row, &widths, slipfork::ui::report::Palette::new(false)).contains('\r')
    );

    let declined = Row::settled(
        Some(Counter { index: 2, total: 3 }),
        "image",
        "base",
        Outcome::Ok(Done::Declined),
        Some(420),
    );
    let widths = plan_widths(&[&declined]);
    assert_eq!(
        completed_row(&declined, &widths, slipfork::ui::report::Palette::new(true)),
        "\u{1b}[38;5;244m•\u{1b}[0m \u{1b}[38;5;244m[2/3]\u{1b}[0m \u{1b}[35mimage\u{1b}[0m  \u{1b}[1mbase\u{1b}[0m  \u{1b}[32mup to date\u{1b}[0m  \u{1b}[38;5;244m420ms\u{1b}[0m"
    );
    assert_eq!(
        completed_row(
            &declined,
            &widths,
            slipfork::ui::report::Palette::new(false)
        ),
        "• [2/3] image  base  up to date  420ms"
    );

    assert_eq!(elapsed_text(0), "<1ms");
    assert_eq!(elapsed_text(420), "420ms");
    assert_eq!(elapsed_text(1_200), "1.2s");

    assert_eq!(pane_geometry(120), Some(24));
    assert_eq!(pane_geometry(80), Some(24));
    assert_eq!(pane_geometry(79), None);

    let elapsed = Duration::from_millis(1_200);
    let six_of_ten = BarProgress::outer(6, 10);
    let panel =
        console::strip_ansi_codes(&panel_line('-', six_of_ten, "Starting api…", elapsed, 120))
            .into_owned();
    assert_eq!(
        panel,
        "- [██████████████░░░░░░░░░░]   6/10  60% · Starting api… · 1.2s"
    );
    let cells = panel
        .split_once('[')
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(cells, _)| cells)
        .expect("the panel keeps its bar");
    assert_eq!(cells.chars().count(), 24, "{panel}");
    assert_eq!(cells.matches('█').count(), 14, "{panel}");
    assert_eq!(
        console::strip_ansi_codes(&panel_line('-', six_of_ten, "Starting api…", elapsed, 40))
            .into_owned(),
        "-  6/10  60% · Starting api… · 1.2s"
    );
    assert_eq!(
        console::strip_ansi_codes(&panel_line('-', six_of_ten, "Starting api…", elapsed, 79))
            .into_owned(),
        "-  6/10  60% · Starting api… · 1.2s"
    );
    assert!(!panel.contains(ANSI), "{panel}");
    assert!(!panel.contains('\r'), "{panel}");

    let mid_build = console::strip_ansi_codes(&panel_line(
        '⠸',
        BarProgress {
            done: 0,
            total: 2,
            num: 2,
            den: 8,
        },
        "[1/2] image api · step 3/4 RUN",
        Duration::from_millis(200),
        110,
    ))
    .into_owned();
    assert_eq!(
        mid_build,
        "⠸ [██████░░░░░░░░░░░░░░░░░░]  0/2  25% · [1/2] image api · step 3/4 RUN · 0.2s"
    );

    for spinner in ['|', '/', '-', '\\'] {
        let raw = panel_line(
            spinner,
            BarProgress::outer(3, 10),
            "Restarting api…",
            Duration::from_millis(50),
            80,
        );
        assert!(
            raw.contains('\u{1b}'),
            "the styled build keeps its SGR: {raw:?}"
        );
        let line = console::strip_ansi_codes(&raw).into_owned();
        assert!(line.starts_with(spinner), "{line}");
        assert!(!line.contains('\u{1b}') && !line.contains('\r'), "{line}");
        let cells = line
            .split_once('[')
            .and_then(|(_, rest)| rest.split_once(']'))
            .map(|(bar, _)| bar)
            .unwrap_or_else(|| panic!("the plain line keeps its bar: {line}"));
        assert_eq!(
            cells.matches('█').count() + cells.matches('░').count(),
            24,
            "{line}"
        );
    }
}
