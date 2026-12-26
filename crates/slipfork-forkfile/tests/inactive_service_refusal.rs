//! A runtime `env` read of a service that no enabled `on` branch declares is refused at the read,
//! through the public API: `compile_unrooted`, the feature edits, the refusal, and evaluation.

use slipfork_forkfile::{
    Diagnostics, FeatureEdit, FeatureSet, GeneratorSpec, Resolvers, compile_unrooted,
};

/// `worker` exists only under `on mail`, which is off unless a feature edit enables it.
const MAIL_WORKER: &str = r#"# forkfile: 0.1

features {
  mail
}

image api . {
  env {
    API_URL = worker.private_url
  }

  on mail {
    service worker {
      port 9000
      run: app
    }
  }
}
"#;

fn features(document: &slipfork_forkfile::Forkfile, edits: &[&str]) -> FeatureSet {
    let edits: Vec<FeatureEdit> = edits
        .iter()
        .map(|text| text.parse().expect("a valid feature edit"))
        .collect();
    document
        .resolve_features(false, &edits)
        .expect("the edits name declared features")
}

fn refusal(source: &str, edits: &[&str]) -> Diagnostics {
    let checked = compile_unrooted(source).expect("the fixture compiles");
    let features = features(&checked.document, edits);
    checked.document.inactive_service_reads_with(&features)
}

/// The `API_URL` value of image `api` once evaluated under `edits`, if it resolves.
fn api_url(source: &str, edits: &[&str]) -> Option<String> {
    let checked = compile_unrooted(source).expect("the fixture compiles");
    let features = features(&checked.document, edits);
    let secret = |_: &str, _: &str, _: Option<&GeneratorSpec>| -> Option<String> { None };
    let var = |_: &str, _: Option<&GeneratorSpec>| -> Option<String> { None };
    let resolvers = Resolvers {
        secret: &secret,
        var: &var,
    };
    checked
        .document
        .eval_all_env_with_features("acme", "http", &resolvers, &features)
        .get("api")
        .and_then(|env| env.get("API_URL"))
        .map(|(value, _)| value.clone())
}

#[test]
fn a_read_of_a_service_declared_only_under_a_disabled_branch_is_refused_at_its_line_and_column() {
    let diagnostics = refusal(MAIL_WORKER, &[]);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let first = diagnostics.first().expect("one refusal");
    assert_eq!((first.span.line(), first.span.col()), (9, 15));
    assert_eq!(
        first.message,
        "`worker.private_url` points at service `worker`, which is not active on this branch"
    );
    assert_eq!(
        first.next,
        "declare 'worker' for the active features, or drop the value"
    );
}

#[test]
fn enabling_the_declaring_branch_with_a_feature_edit_makes_the_read_resolve() {
    assert!(refusal(MAIL_WORKER, &["+mail"]).is_empty());
    assert_eq!(
        api_url(MAIL_WORKER, &["+mail"]).as_deref(),
        Some("http://127.0.0.1:9000")
    );
}

#[test]
fn an_unconditional_service_is_active_under_every_feature_set() {
    let source = "# forkfile: 0.1\n\nimage api . {\n  env {\n    API_URL = worker.private_url\n  }\n\n  service worker {\n    port 9000\n    run: app\n  }\n}\n";
    assert!(refusal(source, &["-dev"]).is_empty());
    assert_eq!(
        api_url(source, &["-dev"]).as_deref(),
        Some("http://127.0.0.1:9000")
    );
}

#[test]
fn a_read_inside_a_disabled_branch_is_never_refused_but_an_enabled_one_is() {
    let source = "# forkfile: 0.1\n\nfeatures {\n  mail\n}\n\nimage api . {\n  env {\n    on mail: API_URL = worker.private_url\n  }\n\n  on dev {\n    service worker {\n      port 9000\n      run: app\n    }\n  }\n}\n";
    assert!(
        refusal(source, &[]).is_empty(),
        "the `mail` read is inactive"
    );
    assert_eq!(
        api_url(source, &[]),
        None,
        "an inactive entry is not evaluated"
    );
    assert_eq!(refusal(source, &["-dev", "+mail"]).len(), 1);
}
