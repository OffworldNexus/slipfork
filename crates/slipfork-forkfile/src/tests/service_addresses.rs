use super::*;
use crate::SymbolKind;
use std::collections::BTreeMap;

const ENV_ADDRESSES: &str = r#"# forkfile: 0.1

image frontend . {
  env {
    API_URL = web.private_url
    API_HOST = web.private_host
    API_PORT = web.port
  }

  service web {
    port 3000
    route /
    run: app
  }
}
"#;

/// Every runtime `env` entry under default features, keyed by its name; a value that does not
/// evaluate is absent.
fn runtime_env(source: &str) -> BTreeMap<String, String> {
    runtime_env_groups(source).into_values().flatten().collect()
}

/// Every runtime `env` group under default features, keyed by its component.
fn runtime_env_groups(source: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let doc = parse(source).expect("parses");
    check(&doc).expect("checks");
    let secret =
        |_: &str, _: &str, _: Option<&crate::expr::GeneratorSpec>| -> Option<String> { None };
    let var = |_: &str, _: Option<&crate::expr::GeneratorSpec>| -> Option<String> { None };
    let resolvers = Resolvers {
        secret: &secret,
        var: &var,
    };
    doc.eval_all_env_with("acme", "http", &resolvers)
        .into_iter()
        .map(|(component, group)| {
            let values = group
                .into_iter()
                .map(|(key, (value, _))| (key, value))
                .collect();
            (component, values)
        })
        .collect()
}

fn env_value(source: &str, key: &str) -> String {
    runtime_env(source)
        .remove(key)
        .unwrap_or_else(|| panic!("`{key}` is not a runtime env entry"))
}

#[test]
fn a_service_address_reaches_env_for_its_unconditional_port() {
    assert_eq!(env_value(ENV_ADDRESSES, "API_URL"), "http://127.0.0.1:3000");
    assert_eq!(env_value(ENV_ADDRESSES, "API_HOST"), "127.0.0.1");
    assert_eq!(env_value(ENV_ADDRESSES, "API_PORT"), "3000");
}

/// The `specs/01-forkfile.md` §5 "Service properties" example, verbatim.
const SPEC_CROSS_IMAGE: &str = r#"# forkfile: 0.1

image api . {
  service web {
    port 8000
    route /api
    run: @uv run uvicorn app.main:app --host 0.0.0.0 --port $port
  }
}

image frontend ./frontend {
  env {
    API_URL = web.private_url
  }

  service front {
    port 3000
    route /
    run: node server.js
  }
}
"#;

#[test]
fn a_service_address_crosses_images_because_services_share_one_namespace() {
    let groups = runtime_env_groups(SPEC_CROSS_IMAGE);
    assert_eq!(groups["frontend"]["API_URL"], "http://127.0.0.1:8000");
}

#[test]
fn every_service_property_the_checker_names_is_answered_by_the_evaluator() {
    let properties = SymbolKind::Service
        .properties()
        .expect("services have typed properties");
    let entries: String = properties
        .iter()
        .map(|property| format!("    SVC_{} = web.{property}\n", property.to_uppercase()))
        .collect();
    let source = format!(
        "# forkfile: 0.1\n\nimage api . {{\n  env {{\n{entries}  }}\n\n  service web {{\n    port 3000\n    run: app\n  }}\n}}\n"
    );
    let env = runtime_env(&source);
    for property in properties {
        let key = format!("SVC_{}", property.to_uppercase());
        assert!(
            env.contains_key(&key),
            "the evaluator answers no `web.{property}` although the checker names it"
        );
    }
}

const DEV_ONLY_PORT: &str = r#"# forkfile: 0.1

image frontend . {
  env {
    API_URL = web.private_url
  }

  service web {
    run: app
    on dev { port 3000 }
  }
}
"#;

#[test]
fn a_conditional_port_fails_the_address_at_its_line_with_a_remedy() {
    let doc = parse(DEV_ONLY_PORT).expect("parses");
    let (_, diags) = check(&doc).expect_err("`web.private_url` needs an unconditional port");
    let rendered = diags.render(DEV_ONLY_PORT);
    assert!(rendered.contains("Forkfile:5:15"), "{rendered}");
    assert!(
        rendered.contains("service `web` has no unconditional `port`"),
        "{rendered}"
    );
    assert!(
        rendered.contains("next: declare 'port' unconditionally in service 'web'"),
        "{rendered}"
    );
}

const MISSING_PORT: &str = r#"# forkfile: 0.1

image frontend . {
  env {
    API_HOST = web.private_host
  }

  service web {
    run: app
  }
}
"#;

#[test]
fn a_missing_port_fails_the_host_with_the_same_remedy() {
    let doc = parse(MISSING_PORT).expect("parses");
    let (_, diags) = check(&doc).expect_err("`web.private_host` needs an unconditional port");
    let rendered = diags.render(MISSING_PORT);
    assert!(rendered.contains("Forkfile:5:16"), "{rendered}");
    assert!(
        rendered.contains("next: declare 'port' unconditionally in service 'web'"),
        "{rendered}"
    );
}

const UNKNOWN_ADDRESS: &str = r#"# forkfile: 0.1

image frontend . {
  env {
    API_FOO = web.foo
  }

  service web {
    port 3000
    run: app
  }
}
"#;

#[test]
fn an_unknown_service_property_lists_every_address_and_the_name() {
    let doc = parse(UNKNOWN_ADDRESS).expect("parses");
    let (_, diags) = check(&doc).expect_err("`foo` is not a service property");
    let rendered = diags.render(UNKNOWN_ADDRESS);
    assert!(rendered.contains("Forkfile:5:15"), "{rendered}");
    assert!(
        rendered.contains("`web` has no property `foo`"),
        "{rendered}"
    );
    assert!(
        rendered.contains(
            "next: use `web.` followed by one of `private_host`, `port`, `private_url`, `name`"
        ),
        "{rendered}"
    );
}

const RETIRED_NAMES: &str = r#"# forkfile: 0.1

image frontend . {
  env {
    API_URL = web.url
    API_HOST = web.host
    API_PORT = web.port
  }

  service web {
    port 3000
    route /
    run: app
  }
}
"#;

#[test]
fn the_retired_url_and_host_are_refused_at_their_line_with_the_new_spelling() {
    let doc = parse(RETIRED_NAMES).expect("parses");
    let (_, diags) = check(&doc).expect_err("`web.url` and `web.host` were renamed");
    let rendered = diags.render(RETIRED_NAMES);
    assert_eq!(diags.len(), 2, "{rendered}");
    assert!(rendered.contains("Forkfile:5:15"), "{rendered}");
    assert!(rendered.contains("Forkfile:6:16"), "{rendered}");
    assert!(
        rendered.contains("`web.url` was renamed to `web.private_url`"),
        "{rendered}"
    );
    assert!(
        rendered.contains("`web.host` was renamed to `web.private_host`"),
        "{rendered}"
    );
    assert!(
        rendered.contains(
            "next: write `web.private_url`; a service's internal address is private to its world"
        ),
        "{rendered}"
    );
    assert!(
        !rendered.contains("`web.port` was renamed"),
        "the port keeps its name: {rendered}"
    );
}

const BUILD_ADDRESS: &str = r#"# forkfile: 0.1

image api . {
  arg URL = web.private_url
  arg HOST = web.private_host
  arg PORT = web.port

  service web {
    port 3000
    route /
    run: app
  }
}
"#;

#[test]
fn a_runtime_address_is_refused_in_a_build_time_arg_and_the_port_is_not() {
    let doc = parse(BUILD_ADDRESS).expect("parses");
    let (_, diags) =
        check(&doc).expect_err("`web.private_url` and `web.private_host` are runtime-only");
    let rendered = diags.render(BUILD_ADDRESS);
    assert!(rendered.contains("Forkfile:4:13"), "{rendered}");
    assert!(
        rendered.contains(
            "`arg URL`: `web.private_url` exists only at runtime, so a build-time `arg` cannot read it"
        ),
        "{rendered}"
    );
    assert!(
        rendered.contains(
            "`arg HOST`: `web.private_host` exists only at runtime, so a build-time `arg` cannot read it"
        ),
        "{rendered}"
    );
    assert!(
        rendered.contains(
            "next: use 'env' for runtime service addresses; 'arg' takes build-time values such as web.port"
        ),
        "{rendered}"
    );
    assert!(!rendered.contains("`arg PORT`"), "{rendered}");
}

#[test]
fn a_retired_name_in_a_build_time_arg_is_refused_with_the_new_spelling() {
    let source = BUILD_ADDRESS
        .replace("web.private_url", "web.url")
        .replace("web.private_host", "web.host");
    let doc = parse(&source).expect("parses");
    let (_, diags) = check(&doc).expect_err("`web.url` was renamed");
    let rendered = diags.render(&source);
    assert!(
        rendered.contains("`arg URL`: `web.url` was renamed to `web.private_url`"),
        "{rendered}"
    );
}

#[test]
fn a_build_time_arg_still_binds_the_service_port() {
    let port_only = BUILD_ADDRESS
        .replace("  arg URL = web.private_url\n", "")
        .replace("  arg HOST = web.private_host\n", "");
    let doc = parse(&port_only).expect("parses");
    check(&doc).expect("`web.port` stays a build-time value");
    let dev = doc.default_features();
    assert_eq!(
        doc.eval_image_args_with("acme", "http", "api", &dev)["PORT"],
        "3000"
    );
}
