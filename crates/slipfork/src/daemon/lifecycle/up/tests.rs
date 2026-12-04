//! Request-shape and ancestor-notice tests for `up`.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::json;
use slipfork_world::WorldName;

use super::{invoking_env, missing_checkout, unset_env_ref};

/// `$env.KEY` resolves only from the request's own `env`: a key absent there is unset even
/// when the daemon process happens to carry it, because the daemon never looks.
#[test]
fn env_refs_resolve_from_the_request_env_alone() {
    let keys = vec!["DOCS_ORIGIN".to_owned(), "API_TOKEN".to_owned()];
    let request = invoking_env(&json!({
        "project": "/abs/app",
        "env": { "DOCS_ORIGIN": "http://docs.localhost:8123", "PATH": "/usr/bin" },
    }))
    .expect("a string-valued env parses");
    assert_eq!(
        unset_env_ref(&keys, &request),
        Some("API_TOKEN"),
        "the first key the request does not carry is the refusal"
    );
    let complete: BTreeMap<String, String> = request
        .into_iter()
        .chain([("API_TOKEN".to_owned(), "t".to_owned())])
        .collect();
    assert_eq!(unset_env_ref(&keys, &complete), None);
}

/// The request must carry an `env` object of strings; a missing or typed-wrong field is
/// refused rather than silently spawning `__supervise` with an empty environment.
#[test]
fn invoking_env_refuses_a_request_without_a_string_env() {
    let missing = invoking_env(&json!({ "project": "/abs/app" }))
        .expect_err("a request without `env` is malformed");
    assert_eq!(missing.code, "bad-params");
    let numeric = invoking_env(&json!({ "env": { "PORT": 8000 } }))
        .expect_err("a non-string value is malformed");
    assert!(numeric.message.contains("`env.PORT` must be a string"));
}

/// The fail-closed ancestor notice names the role, world, and path with exactly one remedy.
#[test]
fn missing_checkout_names_the_world_and_its_one_remedy() {
    let world = WorldName::parse("test1").expect("valid world");
    let failure = missing_checkout("root world", &world, Path::new("/abs/test1"));
    assert_eq!(failure.code, "no-checkout");
    assert!(
        failure
            .message
            .contains("the fork's root world `test1` has no checkout at `/abs/test1`"),
        "{}",
        failure.message
    );
    assert!(
        failure.message.contains(
            "next: restore `/abs/test1`, run `slipfork up` there, then retry `slipfork fork`"
        ),
        "{}",
        failure.message
    );
    assert_eq!(
        failure.message.matches("next:").count(),
        1,
        "{}",
        failure.message
    );

    let parent = missing_checkout("parent world", &world, Path::new("/abs/test1/.forks/feat"));
    assert!(
        parent.message.contains("the fork's parent world `test1`"),
        "{}",
        parent.message
    );
    assert_eq!(
        parent.message.matches("next:").count(),
        1,
        "{}",
        parent.message
    );
}
