//! Real-disk projection of one checkout's `Forkfile` into the live and stopped rows. Every case
//! writes real files into a scratch directory under `/var/tmp`; no daemon boots and nothing mocks.

use std::fs;
use std::path::Path;

use super::{LiveFacts, Projection, WorldView};

fn scratch() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("ps-projection")
        .tempdir_in("/var/tmp")
        .expect("create a disk temp directory")
}

/// A stopped world: no live supervisor, pods, or fork.
fn stopped(project: &Path) -> WorldView {
    WorldView::new(project, "demo", None, LiveFacts::default(), &[])
}

/// A checkout whose implicit image has no `./<id>` folder projects nothing and names the one
/// `Forkfile:L:C` refusal; the folder makes the same Forkfile project.
#[test]
fn a_missing_image_folder_projects_nothing_and_names_the_refusal() {
    let dir = scratch();
    let project = dir.path();
    fs::write(
        project.join("Forkfile"),
        "# forkfile: 0.1\n\nimage api {\n  service api {\n    port 8000\n  }\n}\n",
    )
    .expect("write the Forkfile");

    let Projection::Invalid(problem) = Projection::evaluate(project, None, "demo") else {
        panic!("the missing image folder must refuse the projection");
    };
    assert_eq!(
        problem,
        "Forkfile:3:7: image `api` has no folder `./api`\nnext: create ./api, or name the folder: image api <dir> {"
    );

    fs::create_dir(project.join("api")).expect("create ./api");
    assert!(matches!(
        Projection::evaluate(project, None, "demo"),
        Projection::Projected { .. }
    ));
}

#[test]
fn a_stopped_checkout_names_only_an_invalid_forkfile() {
    let dir = scratch();
    let project = dir.path();
    fs::write(
        project.join("Forkfile"),
        "# forkfile: 0.1\nthis is not a declaration\n",
    )
    .expect("write the broken Forkfile");
    let broken = stopped(project).stopped_problem;
    assert!(
        broken
            .as_deref()
            .is_some_and(|problem| problem.starts_with("Forkfile:")),
        "an invalid Forkfile is the stopped row's one problem: {broken:?}"
    );

    fs::remove_file(project.join("Forkfile")).expect("remove the Forkfile");
    let missing = stopped(project);
    assert_eq!(
        missing.stopped_problem, None,
        "a missing Forkfile leaves a stopped world a bare header"
    );
    assert!(
        missing.problem.is_some(),
        "a live row still names the missing Forkfile"
    );

    let vanished = stopped(&project.join("no-checkout"));
    assert_eq!(
        vanished.stopped_problem, None,
        "a vanished checkout is not a stopped `!` row"
    );
}

#[test]
fn a_stopped_postgres_row_carries_its_declared_databases() {
    let dir = scratch();
    let project = dir.path();
    fs::write(
        project.join("Forkfile"),
        "# forkfile: 0.1\npostgres pg { database app_db }\n",
    )
    .expect("write the Forkfile");
    let world = stopped(project);
    assert_eq!(
        world.stopped_problem, None,
        "a valid Forkfile is no problem"
    );
    let pg = world
        .service_rows()
        .iter()
        .find(|row| row.id == "pg")
        .expect("the declared postgres row");
    assert!(!pg.running, "a stopped row has no live pod: {pg:?}");
    assert_eq!(pg.databases, vec!["app_db".to_owned()], "{pg:?}");
}
