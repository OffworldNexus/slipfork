use super::*;

/// `$web.private_url` at line 10, columns 15 to 31: four spaces of indent plus `run: curl `.
const RUN_LINE: &str = "# forkfile: 0.1\n\ndomain main\nvalkey cache\n\nimage backend . {\n  service web {\n    port 3000\n    route /\n    run: curl $web.private_url/health\n  }\n}\n";

/// `$cache.host` at line 6, columns 22 to 33.
const BEFORE_START: &str = "# forkfile: 0.1\n\nvalkey cache\n\nimage backend . {\n  before-start: curl $cache.host\n  service web {\n    port 3000\n    route /\n  }\n}\n";

/// `$backend.url` on an `image` id, which has no properties: line 7, columns 15 to 27.
const IMAGE_READ: &str = "# forkfile: 0.1\n\nimage backend . {\n  service web {\n    port 3000\n    route /\n    run: curl $backend.url\n  }\n}\n";

/// A service that reuses its image slot: `$api.private_url` at line 9, columns 15 to 31.
const SLOT_READ: &str = "# forkfile: 0.1\n\ndomain main\n\nimage api . {\n  service api {\n    port 8000\n    route /api\n    run: curl $api.private_url\n  }\n}\n";

/// One read inside an `on dev:` line (line 8) and one inside an inactive `on !dev` block (line 10).
const ON_BRANCHES: &str = "# forkfile: 0.1\n\nimage backend . {\n  service web {\n    port 3000\n    route /\n    run {\n      on dev: curl $web.private_url\n      on !dev {\n        node $web.private_url\n      }\n    }\n  }\n}\n";

/// Shell text that names no declared symbol, plus a bare declared `$web`, `$port`, and `$port.url`.
const SHELL_TEXT: &str = "# forkfile: 0.1\n\ndomain main\n\nimage backend . {\n  service web {\n    port 3000\n    route /\n    run: sh -c 'echo $HOME.bak $foo.bar $nope.url $web $port $port.url $env.KEY $1.x'\n  }\n}\n";

/// The `is shell text in a command` refusals `check` reports for `source`.
fn refusals(source: &str) -> Diagnostics {
    let doc = parse(source).expect("parses");
    let diags = match check(&doc) {
        Ok(_) => Diagnostics::new(),
        Err((_, diags)) => diags,
    };
    Diagnostics {
        items: diags
            .items
            .into_iter()
            .filter(|diagnostic| diagnostic.message.contains("is shell text in a command"))
            .collect(),
    }
}

/// The only refusal `source` produces.
fn single_refusal(source: &str) -> Diagnostic {
    let diags = refusals(source);
    assert_eq!(diags.len(), 1, "{diags:?}");
    diags.items[0].clone()
}

#[test]
fn run_line_refuses_the_property_read_at_its_dollar_with_one_remedy() {
    let diag = single_refusal(RUN_LINE);
    assert_eq!((diag.span.start.line, diag.span.start.col), (10, 15));
    assert_eq!((diag.span.end.line, diag.span.end.col), (10, 31));
    assert_eq!(
        diag.message,
        "`$web.private_url` is shell text in a command: the shell expands `$web` to empty"
    );
    assert_eq!(
        diag.next,
        "put the value in an `env` entry, `env { WEB_PRIVATE_URL = web.private_url }`, then write `$WEB_PRIVATE_URL`"
    );
    let caret = format!("{}^", " ".repeat(14));
    let rendered = refusals(RUN_LINE).render(RUN_LINE);
    assert!(
        rendered.starts_with(&format!(
            "Forkfile:10:15\n    run: curl $web.private_url/health\n{caret}\n"
        )),
        "{rendered}"
    );
}

#[test]
fn before_start_hook_refuses_a_declared_property_read() {
    let diag = single_refusal(BEFORE_START);
    assert_eq!((diag.span.start.line, diag.span.start.col), (6, 22));
    assert_eq!((diag.span.end.line, diag.span.end.col), (6, 33));
    assert_eq!(
        diag.message,
        "`$cache.host` is shell text in a command: the shell expands `$cache` to empty"
    );
    assert_eq!(
        diag.next,
        "put the value in an `env` entry, `env { CACHE_HOST = cache.host }`, then write `$CACHE_HOST`"
    );
}

#[test]
fn an_image_id_is_refused_and_its_remedy_drops_the_property() {
    let diag = single_refusal(IMAGE_READ);
    assert_eq!((diag.span.start.line, diag.span.start.col), (7, 15));
    assert_eq!((diag.span.end.line, diag.span.end.col), (7, 27));
    assert_eq!(
        diag.message,
        "`$backend.url` is shell text in a command: the shell expands `$backend` to empty"
    );
    assert_eq!(
        diag.next,
        "`backend` has no properties; drop `.url` or write the value yourself"
    );
}

#[test]
fn a_service_sharing_its_image_slot_gets_the_env_remedy() {
    let diag = single_refusal(SLOT_READ);
    assert_eq!((diag.span.start.line, diag.span.start.col), (9, 15));
    assert_eq!((diag.span.end.line, diag.span.end.col), (9, 31));
    assert_eq!(
        diag.next,
        "put the value in an `env` entry, `env { API_PRIVATE_URL = api.private_url }`, then write `$API_PRIVATE_URL`"
    );
}

#[test]
fn on_branches_and_run_blocks_are_refused_in_every_branch() {
    let diags = refusals(ON_BRANCHES);
    let at: Vec<(u32, u32)> = diags
        .items
        .iter()
        .map(|diagnostic| (diagnostic.span.line(), diagnostic.span.col()))
        .collect();
    assert_eq!(at, [(8, 20), (10, 14)], "{diags:?}");
}

#[test]
fn undeclared_names_and_bare_symbols_stay_shell_text() {
    let doc = parse(SHELL_TEXT).expect("parses");
    let checked = check(&doc);
    assert!(
        checked.is_ok(),
        "{:?}",
        checked.err().map(|(_, diags)| diags)
    );
}

#[test]
fn property_read_takes_two_identifiers_joined_by_one_dot() {
    assert_eq!(crate::lexer::property_read("a.b"), Some(("a", "b")));
    assert_eq!(crate::lexer::property_read("_x.y2"), Some(("_x", "y2")));
    assert_eq!(crate::lexer::property_read("a.b-c"), Some(("a", "b")));
    assert_eq!(crate::lexer::property_read("1.x"), None);
    assert_eq!(crate::lexer::property_read("a."), None);
    assert_eq!(crate::lexer::property_read("a..b"), None);
    assert_eq!(crate::lexer::property_read("a-b.c"), None);
    assert_eq!(crate::lexer::property_read("a"), None);
}

/// A retired `$web.url` in a `run:` command: the remedy names the new property, never the old one.
const RETIRED_RUN: &str = "# forkfile: 0.1\n\ndomain main\nvalkey cache\n\nimage backend . {\n  service web {\n    port 3000\n    route /\n    run: curl $web.url/health\n  }\n}\n";

#[test]
fn a_retired_name_in_a_run_command_is_remedied_with_the_new_spelling() {
    let diag = single_refusal(RETIRED_RUN);
    assert_eq!(
        diag.next,
        "put the value in an `env` entry, `env { WEB_PRIVATE_URL = web.private_url }`, then write `$WEB_PRIVATE_URL`"
    );
    assert!(!diag.next.contains("web.url }"), "{}", diag.next);
    assert!(!diag.next.contains("WEB_URL"), "{}", diag.next);
}

#[test]
fn property_read_text_round_trips_through_fmt_and_lowering() {
    let doc = parse(RUN_LINE).expect("parses");
    let formatted = format(&doc);
    assert!(
        formatted.contains("run: curl $web.private_url/health\n"),
        "{formatted}"
    );
    assert_eq!(doc, parse(&formatted).expect("formatted output reparses"));
    assert_eq!(formatted, format(&parse(&formatted).expect("reparses")));
    assert_eq!(
        EnvRefs::lower("echo $1.x $port.url $HOME.bak").text,
        "echo $1.x $port.url $HOME.bak"
    );
}
