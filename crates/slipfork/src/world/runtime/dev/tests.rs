//! Pure path mappings of the dev mount, including #230's longest-overlay resolution.

use std::path::{Path, PathBuf};

use std::fs;

use super::{DevMount, existing_mount_point, host_path, overlay_destinations, relative_context};

fn mount(workdir: &str, rel: &str, context: &str, overlays: &[&str]) -> DevMount {
    DevMount {
        image: "api".to_owned(),
        workdir: workdir.to_owned(),
        context: PathBuf::from(context),
        context_rel: rel.to_owned(),
        overlays: overlays.iter().map(|dest| (*dest).to_owned()).collect(),
    }
}

/// A venv mask binds only over a `.venv` the checkout already has: absent makes nothing, a real
/// directory is covered, and a symlink or a file is refused with a remedy.
#[test]
fn an_existing_venv_mask_is_never_created_in_the_checkout() {
    let root = tempfile::Builder::new()
        .prefix("venv-mask")
        .tempdir_in("/var/tmp")
        .expect("tempdir under /var/tmp");
    let project = root.path();
    let venv = project.join(".venv");
    let dev = mount("/app", "", &project.display().to_string(), &["/app"]);
    let pod = "/app/.venv";

    assert_eq!(existing_mount_point(Some(&dev), project, pod), Ok(None));
    assert!(
        fs::symlink_metadata(&venv).is_err(),
        "an absent .venv must not be created"
    );

    fs::create_dir(&venv).expect("real .venv");
    assert_eq!(
        existing_mount_point(Some(&dev), project, pod),
        Ok(Some(venv.clone()))
    );

    fs::remove_dir(&venv).expect("remove .venv");
    std::os::unix::fs::symlink(project, &venv).expect("symlink .venv");
    let error =
        existing_mount_point(Some(&dev), project, pod).expect_err("a symlink .venv is refused");
    assert!(
        error.contains("symlink") && error.contains("next:"),
        "{error}"
    );

    fs::remove_file(&venv).expect("remove symlink");
    fs::write(&venv, b"not a dir").expect("file .venv");
    let error =
        existing_mount_point(Some(&dev), project, pod).expect_err("a file .venv is refused");
    assert!(
        error.contains("not a directory") && error.contains("next:"),
        "{error}"
    );
}

/// A root context's checkout bind already shows `/project`, so only paths beside it overlay.
#[test]
fn the_root_context_keeps_the_checkout_bind_under_project() {
    assert_eq!(
        overlay_destinations("/app", Some("/srv"), "/project"),
        ["/app".to_owned(), "/srv".to_owned()]
    );
    assert_eq!(
        overlay_destinations("/app", Some("/app"), "/project"),
        ["/app".to_owned()]
    );
    assert_eq!(
        overlay_destinations("/app", Some("/"), "/project"),
        ["/app".to_owned()]
    );
    assert_eq!(
        overlay_destinations("/project/ai", Some("/srv"), "/project"),
        ["/srv".to_owned()]
    );
    assert!(overlay_destinations("/project", None, "/project").is_empty());
}

/// A subfolder context is overlaid at its `WORKDIR` even under `/project`, except where the
/// checkout bind already shows the context itself (`/project/api`) or beneath it.
#[test]
fn a_subfolder_context_is_overlaid_at_its_workdir_even_under_project() {
    assert_eq!(
        overlay_destinations("/project", None, "/project/api"),
        ["/project".to_owned()]
    );
    assert!(overlay_destinations("/project/api", None, "/project/api").is_empty());
    assert!(overlay_destinations("/project/api/src", None, "/project/api").is_empty());
    assert_eq!(
        overlay_destinations("/project/apix", None, "/project/api"),
        ["/project/apix".to_owned()],
        "a string prefix is a sibling, not the context"
    );
}

#[test]
fn trailing_slashes_relative_and_root_destinations_never_duplicate_or_escape() {
    assert_eq!(
        overlay_destinations("/app/", Some("/app"), "/project"),
        ["/app".to_owned()]
    );
    assert_eq!(
        overlay_destinations("/app", Some("/srv/"), "/project"),
        ["/app".to_owned(), "/srv".to_owned()]
    );
    assert!(overlay_destinations("app", Some("srv"), "/project").is_empty());
    assert_eq!(
        overlay_destinations("/app", Some(""), "/project"),
        ["/app".to_owned()]
    );
}

/// A subfolder context's lockfile directory installs at the context's pod path.
#[test]
fn a_subfolder_context_moves_its_node_install_to_the_context_pod_path() {
    let api = mount("/project", "api", "/var/tmp/demo/api", &["/project"]);
    assert_eq!(
        api.pod_node_target("api"),
        Ok("/project/node_modules".to_owned())
    );
    assert_eq!(
        api.pod_node_target("api/packages/web"),
        Ok("/project/packages/web/node_modules".to_owned())
    );
}

/// A lockfile above a subfolder context that an overlay hides has no pod path: its install would
/// land inside the context, so it is refused with one line and a `next:` remedy.
#[test]
fn a_lockfile_above_a_hidden_context_is_refused_with_its_remedy() {
    let api = mount("/project", "api", "/var/tmp/demo/api", &["/project"]);
    let error = api
        .pod_node_target(".")
        .expect_err("a root lockfile under a hidden context has no pod path");
    assert_eq!(
        error.lines().count(),
        2,
        "one line + one `next:` line: {error}"
    );
    assert!(
        error.contains("node install in `.` sits above image `api`'s build context `api`"),
        "{error}"
    );
    assert!(
        error.contains("\nnext: move the lockfile into `api`"),
        "{error}"
    );
    assert!(
        api.pod_node_target("packages/other").is_err(),
        "any lockfile outside the context is refused the same way"
    );
}

/// Without an overlay over the checkout path, a lockfile above the context keeps its checkout
/// path: the checkout bind still shows it, so nothing hides it.
#[test]
fn a_lockfile_above_an_exposed_context_keeps_the_checkout_path() {
    let exposed = mount("/project/api", "api", "/var/tmp/demo/api", &[]);
    assert_eq!(
        exposed.pod_node_target("."),
        Ok("/project/node_modules".to_owned())
    );
    assert_eq!(
        exposed.pod_node_target("api"),
        Ok("/project/api/node_modules".to_owned())
    );
}

#[test]
fn a_root_context_keeps_the_checkout_path_while_no_overlay_moves_it() {
    let root = mount("/project", "", "/var/tmp/demo", &[]);
    assert_eq!(
        root.pod_node_target("front"),
        Ok("/project/front/node_modules".to_owned())
    );
    assert_eq!(
        root.pod_node_target("."),
        Ok("/project/node_modules".to_owned())
    );
    let app = mount("/app", "", "/var/tmp/demo", &["/app"]);
    assert_eq!(
        app.pod_node_target("front"),
        Ok("/app/front/node_modules".to_owned()),
        "a root context overlaid at `/app` overmounts where its `WORKDIR` shows the context"
    );
    assert_eq!(app.pod_node_target("."), Ok("/app/node_modules".to_owned()));
    assert_eq!(
        super::node_targets(None, "front"),
        Ok(vec!["/project/front/node_modules".to_owned()]),
        "a non-dev world keeps the checkout path too"
    );
}

/// A root context overlaid at `/app` with a whole-context `COPY` to `/srv/copy` installs at each
/// path it shows, primary first: the `WORKDIR`, the copy, then the checkout bind's `/project`.
#[test]
fn a_root_install_is_overmounted_at_every_path_the_context_shows() {
    let root = mount("/app", "", "/var/tmp/demo", &["/app", "/srv/copy"]);
    assert_eq!(
        super::node_targets(Some(&root), "."),
        Ok(vec![
            "/app/node_modules".to_owned(),
            "/srv/copy/node_modules".to_owned(),
            "/project/node_modules".to_owned(),
        ])
    );
    assert_eq!(
        super::node_targets(Some(&root), "front"),
        Ok(vec![
            "/app/front/node_modules".to_owned(),
            "/srv/copy/front/node_modules".to_owned(),
            "/project/front/node_modules".to_owned(),
        ]),
        "a lockfile inside a root context follows it to every context root"
    );
}

/// A root-context workspace package (#246) is overmounted at each path the context shows, like its
/// root: the `WORKDIR`, the nested whole-context `COPY` at `/app/src`, then the checkout bind.
#[test]
fn a_workspace_package_is_overmounted_at_every_path_the_root_context_shows() {
    let root = mount("/app", "", "/var/tmp/demo", &["/app", "/app/src"]);
    assert_eq!(
        super::node_targets(Some(&root), "packages/a"),
        Ok(vec![
            "/app/packages/a/node_modules".to_owned(),
            "/app/src/packages/a/node_modules".to_owned(),
            "/project/packages/a/node_modules".to_owned(),
        ])
    );
}

/// A subfolder context overlaid at `/project` hides the checkout bind's `api/`, so its install has
/// the one overlay path.
#[test]
fn a_subfolder_install_overlaid_at_project_has_one_path() {
    let api = mount("/project", "api", "/var/tmp/demo/api", &["/project"]);
    assert_eq!(
        super::node_targets(Some(&api), "api"),
        Ok(vec!["/project/node_modules".to_owned()])
    );
}

/// A subfolder context the checkout bind exposes at `/project/api` installs there, once.
#[test]
fn an_exposed_subfolder_install_has_its_checkout_path_once() {
    let exposed = mount("/project/api", "api", "/var/tmp/demo/api", &[]);
    assert_eq!(
        super::node_targets(Some(&exposed), "api"),
        Ok(vec!["/project/api/node_modules".to_owned()])
    );
}

/// A subfolder context overlaid at `/app` also shows its `api/` at the checkout bind, so the
/// install lands at both paths, the overlay first.
#[test]
fn a_subfolder_install_under_an_overlay_is_overmounted_at_each_path_it_shows() {
    let api = mount("/app", "api", "/var/tmp/demo/api", &["/app"]);
    assert_eq!(
        super::node_targets(Some(&api), "api"),
        Ok(vec![
            "/app/node_modules".to_owned(),
            "/project/api/node_modules".to_owned(),
        ])
    );
    assert_eq!(
        super::node_targets(Some(&api), "."),
        Ok(vec!["/project/node_modules".to_owned()]),
        "a lockfile above the subfolder context keeps only its checkout path"
    );
}

/// The context's `.venv` is masked wherever a pod can reach it: at every overlay, and at the
/// checkout path unless an overlay hides it. No dev mount masks nothing.
#[test]
fn the_context_venv_is_masked_at_every_path_a_pod_can_reach_it() {
    let hidden = mount("/project", "api", "/var/tmp/demo/api", &["/project"]);
    assert_eq!(hidden.venv_targets(), ["/project/.venv"]);
    let exposed = mount("/project/api", "api", "/var/tmp/demo/api", &[]);
    assert_eq!(exposed.venv_targets(), ["/project/api/.venv"]);
    let app = mount("/app", "", "/var/tmp/demo", &["/app"]);
    assert_eq!(app.venv_targets(), ["/app/.venv", "/project/.venv"]);
    let root = mount("/project", "", "/var/tmp/demo", &[]);
    assert_eq!(root.venv_targets(), ["/project/.venv"]);
    assert!(super::venv_targets(None).is_empty());
}

/// A pod path maps to the context it shows, or to the checkout beneath the bind; a root context
/// maps only the checkout, exactly as it always did.
#[test]
fn a_pod_path_maps_to_the_context_it_shows_or_the_checkout_beneath_it() {
    let project = Path::new("/var/tmp/demo");
    let api = mount("/project", "api", "/var/tmp/demo/api", &["/project"]);
    assert_eq!(
        host_path(Some(&api), project, "/project/node_modules"),
        Some(PathBuf::from("/var/tmp/demo/api/node_modules"))
    );
    assert_eq!(
        host_path(Some(&api), project, "/project"),
        Some(PathBuf::from("/var/tmp/demo/api"))
    );
    let root = mount("/project", "", "/var/tmp/demo", &[]);
    assert_eq!(
        host_path(Some(&root), project, "/project/front"),
        Some(PathBuf::from("/var/tmp/demo/front"))
    );
    assert_eq!(
        host_path(Some(&root), project, "/app"),
        None,
        "without an overlay a root context backs only what the checkout shows"
    );
    let app = mount("/app", "", "/var/tmp/demo", &["/app"]);
    assert_eq!(
        host_path(Some(&app), project, "/app/node_modules"),
        Some(PathBuf::from("/var/tmp/demo/node_modules")),
        "a root context overlaid at `/app` backs it with the live checkout"
    );
    assert_eq!(
        host_path(None, project, "/project/front"),
        Some(PathBuf::from("/var/tmp/demo/front")),
        "a non-dev world still maps the checkout bind"
    );
}

/// #230: a pod path under nested overlays resolves through the longest overlay that holds it, never
/// the first one listed. `WORKDIR /app` with `COPY . /app/src` backs the same context twice, so
/// `/app/src/x` is `<context>/x`, and `/app/srcx` is a sibling of `/app/src`, not beneath it.
#[test]
fn a_pod_path_under_nested_overlays_resolves_through_the_longest_overlay() {
    let project = Path::new("/var/tmp/demo");
    let outer_first = mount("/app", "", "/var/tmp/demo", &["/app", "/app/src"]);
    let inner_first = mount("/app", "", "/var/tmp/demo", &["/app/src", "/app"]);
    for dev in [&outer_first, &inner_first] {
        for (pod, host) in [
            ("/app/src/x", "/var/tmp/demo/x"),
            ("/app/y", "/var/tmp/demo/y"),
            ("/app/srcx", "/var/tmp/demo/srcx"),
        ] {
            assert_eq!(
                host_path(Some(dev), project, pod),
                Some(PathBuf::from(host)),
                "overlays {:?}: `{pod}` must resolve to `{host}`",
                dev.overlays
            );
        }
    }
}

/// A build context is a normalized descendant of the checkout or it is not mounted at all.
#[test]
fn a_context_outside_the_checkout_or_with_parent_steps_has_no_relative_path() {
    let project = Path::new("/var/tmp/demo");
    assert_eq!(
        relative_context(project, Path::new("/var/tmp/demo")),
        Some(String::new())
    );
    assert_eq!(
        relative_context(project, Path::new("/var/tmp/demo/./api/")),
        Some("api".to_owned())
    );
    assert_eq!(
        relative_context(project, Path::new("/var/tmp/demo/api/packages/web")),
        Some("api/packages/web".to_owned())
    );
    assert_eq!(
        relative_context(project, Path::new("/var/tmp/other/api")),
        None
    );
    assert_eq!(
        relative_context(project, Path::new("/var/tmp/demo/../other")),
        None
    );
    assert_eq!(
        relative_context(project, Path::new("/var/tmp/demo/api/../../x")),
        None
    );
}
