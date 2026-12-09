//! The implicit `image <id> { ... }` form on real folders: `./<id>` is the build context, the
//! root-aware compile refuses a missing or non-directory `./<id>` on the id token (also behind a
//! feature), the explicit forms keep their folders exactly as written, the planner's stamp
//! directory is unchanged, and `fmt` keeps the implicit form.

use std::fs;
use std::path::PathBuf;

use slipfork_forkfile::{
    CheckedForkfile, Diagnostics, Image, ImageSource, TopItem, boot_plan, compile_in,
    compile_unrooted, format, format_check, parse,
};

const IMPLICIT: &str = "# forkfile: 0.1\n\nimage api {\n  service api {\n    port 8000\n  }\n}\n";

const EXPLICIT: &str = "# forkfile: 0.1\n\nimage api . {\n  service api {\n    port 8000\n  }\n}\n\nimage worker ./backend {\n  service worker {\n    port 9000\n  }\n}\n\nimage web api {\n  service web {\n    port 3000\n  }\n}\n\nimage mail from axllent/mailpit:latest {\n  service mail {\n    port 8025\n  }\n}\n";

/// A scratch project on real disk under `/var/tmp`. It fails closed rather than falling back to the
/// RAM-backed `/tmp`.
fn scratch() -> tempfile::TempDir {
    // Mirrors `scratch_base()` in lib.rs: `/var/tmp` on unix keeps heavy state off the RAM-backed
    // `/tmp`; elsewhere (Windows has no `/var/tmp`) it is the platform temp directory.
    let base = if cfg!(unix) {
        PathBuf::from("/var/tmp")
    } else {
        std::env::temp_dir()
    };
    tempfile::tempdir_in(&base).expect("fail closed: create the scratch project on disk")
}

/// Every `image` declared by `source` at the top level, in source order.
fn images(source: &str) -> Vec<Image> {
    let document = parse(source).expect("the fixture parses");
    document
        .items
        .items
        .iter()
        .filter_map(|item| match item {
            TopItem::Image(image) => Some(image.clone()),
            _ => None,
        })
        .collect()
}

/// The build context of the only top-level image in `source`, exactly as written.
fn context_text(source: &str) -> String {
    let image = &images(source)[0];
    image
        .context_dir()
        .to_str()
        .expect("a UTF-8 context")
        .to_owned()
}

/// The diagnostics of a compile that must refuse.
fn refusal(result: Result<CheckedForkfile, Diagnostics>) -> Diagnostics {
    match result {
        Err(diagnostics) => diagnostics,
        Ok(_) => panic!("the compile must refuse the missing folder"),
    }
}

/// The caret line sits under the `token` of the source line that contains `source_line`.
fn assert_caret_under(rendered: &str, source_line: &str, token: &str) {
    let lines: Vec<&str> = rendered.lines().collect();
    let text = lines
        .iter()
        .find(|line| line.contains(source_line))
        .expect("the rendered source line");
    let caret = lines
        .iter()
        .find(|line| line.trim_start().starts_with('^'))
        .expect("the rendered caret line");
    let text_at = text.find(token);
    assert_eq!(caret.find('^'), text_at, "{rendered}");
}

/// One refusal, on the `id` token at `line:col`, with exactly one `next:` line naming both remedies.
fn assert_refused_on(diagnostics: &Diagnostics, source: &str, line: u32, col: u32, id: &str) {
    let rendered = diagnostics.render(source);
    assert_eq!(diagnostics.len(), 1, "{rendered}");
    let first = diagnostics.first().expect("one diagnostic");
    assert_eq!(
        format!("{}:{}", first.span.line(), first.span.col()),
        format!("{line}:{col}"),
        "{rendered}"
    );
    assert!(
        rendered.starts_with(&format!("Forkfile:{line}:{col}\n")),
        "{rendered}"
    );
    assert_eq!(rendered.matches("next:").count(), 1, "{rendered}");
    assert!(
        rendered.contains(&format!(
            "next: create ./{id}, or name the folder: image {id} <dir> {{"
        )),
        "{rendered}"
    );
    assert_caret_under(&rendered, &format!("image {id} {{"), id);
}

#[test]
fn implicit_image_builds_the_folder_named_after_its_id() {
    let project = scratch();
    fs::create_dir(project.path().join("api")).expect("the api folder");
    compile_in(IMPLICIT, project.path()).expect("a present ./api compiles");

    let image = &images(IMPLICIT)[0];
    assert_eq!(image.source, ImageSource::Implicit);
    assert_eq!(context_text(IMPLICIT), "./api");
}

#[test]
fn a_missing_folder_is_refused_on_the_id_token_with_one_next_line() {
    let project = scratch();
    let diagnostics = refusal(compile_in(IMPLICIT, project.path()));
    assert_refused_on(&diagnostics, IMPLICIT, 3, 7, "api");
    let message = diagnostics.first().map(|item| item.message.as_str());
    assert_eq!(message, Some("image `api` has no folder `./api`"));
    assert_eq!(
        diagnostics.refusal_line(),
        "Forkfile:3:7: image `api` has no folder `./api`\nnext: create ./api, or name the folder: image api <dir> {"
    );
}

#[test]
fn a_file_at_the_id_folder_is_refused_too() {
    let project = scratch();
    fs::write(project.path().join("api"), "not a folder\n").expect("write a file at ./api");
    let diagnostics = refusal(compile_in(IMPLICIT, project.path()));
    assert_refused_on(&diagnostics, IMPLICIT, 3, 7, "api");
    let message = diagnostics.first().map(|item| item.message.as_str());
    assert_eq!(message, Some("`./api` is a file, not the image folder"));
}

#[test]
fn an_image_behind_a_feature_still_refuses_a_missing_folder() {
    let source = "# forkfile: 0.1\n\non dev {\n  image api {\n    service api {\n      port 8000\n    }\n  }\n}\n";
    let project = scratch();
    let diagnostics = refusal(compile_in(source, project.path()));
    assert_refused_on(&diagnostics, source, 4, 9, "api");
}

#[test]
fn the_unrooted_compile_never_reads_the_folder() {
    compile_unrooted(IMPLICIT).expect("the buffer-only compile accepts a missing ./api");
}

#[test]
fn explicit_forms_keep_their_folders_exactly_as_written() {
    let project = scratch();
    compile_in(EXPLICIT, project.path()).expect("no explicit folder exists, and none is refused");

    let parsed = images(EXPLICIT);
    let sources: Vec<ImageSource> = parsed.iter().map(|image| image.source.clone()).collect();
    assert_eq!(
        sources,
        [
            ImageSource::Dir(".".to_owned()),
            ImageSource::Dir("./backend".to_owned()),
            ImageSource::Dir("api".to_owned()),
            ImageSource::From("axllent/mailpit:latest".to_owned()),
        ]
    );
    let contexts: Vec<String> = parsed
        .iter()
        .map(|image| image.context_dir().to_str().expect("UTF-8").to_owned())
        .collect();
    let expected: Vec<&str> = vec![".", "./backend", "api", "."];
    assert_eq!(
        contexts.iter().map(String::as_str).collect::<Vec<_>>(),
        expected
    );
}

#[test]
fn a_parent_folder_context_keeps_its_dot_dot() {
    let source = "# forkfile: 0.1\n\nimage x ../shared {\n  service x {\n    port 8000\n  }\n}\n";
    assert_eq!(context_text(source), "../shared");
}

#[test]
fn a_dot_slash_folder_context_and_its_planner_stamp_directory_stay_as_before() {
    let project = scratch();
    let backend = project.path().join("backend");
    fs::create_dir(&backend).expect("the backend folder");
    fs::write(backend.join("uv.lock"), "version = 1\n").expect("write uv.lock");
    let source = "# forkfile: 0.1\n\nimage x ./backend {\n  service x {\n    run: @uv run python -m app\n  }\n}\n";

    assert_eq!(context_text(source), "./backend");
    let plan = boot_plan(&parse(source).expect("the fixture parses"), project.path());
    let node = plan
        .nodes
        .iter()
        .find(|node| node.tool.as_deref() == Some("uv"))
        .expect("a uv prequel node");
    assert_eq!(node.directory, PathBuf::from("backend"));
}

#[test]
fn fmt_keeps_the_implicit_form_and_round_trips_without_a_folder() {
    let formatted = format(&parse(IMPLICIT).expect("the fixture parses"));
    assert!(
        formatted.lines().any(|line| line == "image api {"),
        "{formatted}"
    );
    assert!(!formatted.contains("image api api {"), "{formatted}");

    let again = format_check(&formatted).expect("the formatted text parses");
    assert_eq!(again.formatted, formatted, "fmt must be a fixed point");
    format_check(IMPLICIT).expect("fmt never reads the folder");
}

#[test]
fn an_explicit_folder_named_like_the_id_stays_explicit() {
    let source = "# forkfile: 0.1\n\nimage api api {\n  service api {\n    port 8000\n  }\n}\n";
    let formatted = format(&parse(source).expect("the fixture parses"));
    assert!(
        formatted.lines().any(|line| line == "image api api {"),
        "{formatted}"
    );
    assert_eq!(images(source)[0].source, ImageSource::Dir("api".to_owned()));
}
