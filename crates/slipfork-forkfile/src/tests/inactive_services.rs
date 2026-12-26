use super::*;

/// `worker` exists only under `on dev`. `dev` is on by default, so the read is active unless an
/// edit (`-dev`) drops it.
const UNDER_DEV: &str = "# forkfile: 0.1\n\nimage api . {\n  env {\n    API_URL = worker.private_url\n  }\n\n  on dev {\n    service worker {\n      port 9000\n      run: app\n    }\n  }\n}\n";

/// `UNDER_DEV` with the `env` value replaced by `value`.
fn under_dev_with(value: &str) -> String {
    UNDER_DEV.replace(
        "API_URL = worker.private_url",
        &format!("API_URL = {value}"),
    )
}

fn refusals(source: &str, edits: &[&str]) -> Diagnostics {
    let document = parse(source).expect("parses");
    check(&document).expect("checks");
    let edits: Vec<FeatureEdit> = edits
        .iter()
        .map(|text| text.parse().expect("a valid feature edit"))
        .collect();
    let features = document
        .resolve_features(false, &edits)
        .expect("resolves the features");
    document.inactive_service_reads_with(&features)
}

#[test]
fn a_read_of_a_service_under_a_disabled_branch_is_refused_at_its_span_with_one_remedy() {
    let diagnostics = refusals(UNDER_DEV, &["-dev"]);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let caret = format!("{}^", " ".repeat(14));
    assert_eq!(
        diagnostics.render(UNDER_DEV),
        format!(
            "Forkfile:5:15\n    API_URL = worker.private_url\n{caret}\n`worker.private_url` points at service `worker`, which is not active on this branch\nnext: declare 'worker' for the active features, or drop the value"
        )
    );
}

#[test]
fn refuse_inactive_reads_returns_the_one_line_form_exactly() {
    let document = parse(UNDER_DEV).expect("parses");
    check(&document).expect("checks");
    let dev_off = document
        .resolve_features(false, &["-dev".parse().expect("a valid edit")])
        .expect("resolves");
    assert_eq!(
        document.refuse_inactive_reads(&dev_off),
        Err("Forkfile:5:15: `worker.private_url` points at service `worker`, which is not active on this branch\nnext: declare 'worker' for the active features, or drop the value".to_owned())
    );
    assert_eq!(
        document.refuse_inactive_reads(&document.default_features()),
        Ok(())
    );
}

#[test]
fn the_same_read_is_accepted_while_the_declaring_branch_is_on() {
    assert!(refusals(UNDER_DEV, &[]).is_empty());
}

#[test]
fn every_address_and_name_property_of_an_inactive_service_is_refused() {
    for prop in ["private_url", "private_host", "port", "name"] {
        let source = under_dev_with(&format!("worker.{prop}"));
        let diagnostics = refusals(&source, &["-dev"]);
        assert_eq!(diagnostics.len(), 1, "`worker.{prop}`: {diagnostics:?}");
        let first = diagnostics.first().expect("one refusal");
        assert!(
            first
                .message
                .starts_with(&format!("`worker.{prop}` points")),
            "{first:?}"
        );
    }
}

#[test]
fn a_fallback_default_reading_an_inactive_service_is_refused_exactly_once() {
    let source = under_dev_with("worker.private_url ?? \"x\"");
    assert_eq!(refusals(&source, &["-dev"]).len(), 1);
}

#[test]
fn a_concatenation_reading_an_inactive_service_is_refused_exactly_once() {
    let source = under_dev_with("\"http://\" + worker.private_url");
    assert_eq!(refusals(&source, &["-dev"]).len(), 1);
}

#[test]
fn an_interpolation_reading_an_inactive_service_is_refused_exactly_once_at_the_service_name() {
    let source = under_dev_with("\"${worker.private_url}/x\"");
    let diagnostics = refusals(&source, &["-dev"]);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let first = diagnostics.first().expect("one refusal");
    assert_eq!((first.span.line(), first.span.col()), (5, 18));
}

#[test]
fn a_retired_name_in_an_inactive_env_branch_is_still_refused_as_renamed() {
    let source = "# forkfile: 0.1\n\nfeatures {\n  mail\n}\n\nimage api . {\n  env {\n    on mail: API_URL = web.url\n  }\n\n  service web {\n    port 3000\n    run: app\n  }\n}\n";
    let doc = parse(source).expect("parses");
    let (_, diags) = check(&doc).expect_err("`web.url` was renamed, in every branch");
    let rendered = diags.render(source);
    assert!(
        rendered.contains("`web.url` was renamed to `web.private_url`"),
        "{rendered}"
    );
}

#[test]
fn a_service_declared_only_under_an_inactive_branch_is_refused_as_renamed_then_as_inactive() {
    let source = "# forkfile: 0.1\n\nfeatures {\n  mail\n}\n\nimage api . {\n  env {\n    API_HOST = worker.host\n  }\n\n  on mail {\n    service worker {\n      port 9000\n      run: app\n    }\n  }\n}\n";
    let doc = parse(source).expect("parses");
    let (_, diags) = check(&doc).expect_err("`worker.host` was renamed");
    let rendered = diags.render(source);
    assert!(
        rendered.contains("`worker.host` was renamed to `worker.private_host`"),
        "{rendered}"
    );
    // Once renamed, the read is only refused for the inactive branch.
    let fixed = source.replace("worker.host", "worker.private_host");
    let inactive = refusals(&fixed, &[]);
    assert_eq!(inactive.len(), 1, "{inactive:?}");
    assert!(
        inactive
            .first()
            .expect("one refusal")
            .message
            .starts_with("`worker.private_host` points at service `worker`"),
        "{inactive:?}"
    );
}

#[test]
fn a_file_level_env_group_reading_an_inactive_service_is_refused() {
    let source = "# forkfile: 0.1\n\nenv common {\n  API_URL = worker.private_url\n}\n\nimage api . {\n  on dev {\n    service worker {\n      port 9000\n      run: app\n    }\n  }\n}\n";
    let diagnostics = refusals(source, &["-dev"]);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let first = diagnostics.first().expect("one refusal");
    assert_eq!((first.span.line(), first.span.col()), (4, 13));
}
