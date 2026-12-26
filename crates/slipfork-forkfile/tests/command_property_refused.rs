//! A `$<id>.<prop>` read of a declared symbol in a `run:` or hook command is refused at check time
//! with a location and one `next:` remedy. `fmt` keeps the text byte-identical, and a `$name.prop`
//! that declares nothing still runs as shell text.

use slipfork_forkfile::{EnvRefs, compile_unrooted, format_check};

const REFUSED: &str = "# forkfile: 0.1\n\ndomain main\nvalkey cache\n\nimage backend . {\n  service web {\n    port 3000\n    route /\n    run: curl $web.private_url/health\n  }\n}\n";

const IMAGE_READ: &str = "# forkfile: 0.1\n\nimage backend . {\n  service web {\n    port 3000\n    route /\n    run: curl $backend.url\n  }\n}\n";

#[test]
fn compile_refuses_a_declared_property_read_with_a_location_and_one_remedy() {
    let diags = compile_unrooted(REFUSED).expect_err("`$web.private_url` is refused at check time");
    assert_eq!(diags.len(), 1, "{diags:?}");
    let rendered = diags.render(REFUSED);
    assert!(
        rendered.starts_with("Forkfile:10:15\n    run: curl $web.private_url/health\n"),
        "{rendered}"
    );
    assert!(
        rendered.ends_with(
            "`$web.private_url` is shell text in a command: the shell expands `$web` to empty\nnext: put the value in an `env` entry, `env { WEB_PRIVATE_URL = web.private_url }`, then write `$WEB_PRIVATE_URL`"
        ),
        "{rendered}"
    );
}

#[test]
fn an_image_id_is_refused_and_its_remedy_drops_the_property() {
    let diags = compile_unrooted(IMAGE_READ).expect_err("an image id has no properties");
    assert_eq!(diags.len(), 1, "{diags:?}");
    let rendered = diags.render(IMAGE_READ);
    assert!(
        rendered.starts_with("Forkfile:7:15\n    run: curl $backend.url\n"),
        "{rendered}"
    );
    assert!(
        rendered.ends_with(
            "`$backend.url` is shell text in a command: the shell expands `$backend` to empty\nnext: `backend` has no properties; drop `.url` or write the value yourself"
        ),
        "{rendered}"
    );
}

#[test]
fn fmt_keeps_the_property_read_text_byte_identical() {
    let checked =
        format_check(REFUSED).expect("the refusal is a check-time error, not a parse error");
    assert!(
        checked
            .formatted
            .contains("    run: curl $web.private_url/health\n"),
        "{}",
        checked.formatted
    );
    let again = format_check(&checked.formatted).expect("formatted output reparses");
    assert_eq!(again.formatted, checked.formatted);
}

#[test]
fn undeclared_shell_names_still_compile_and_lower_verbatim() {
    let source = "# forkfile: 0.1\n\nimage backend . {\n  service web {\n    port 3000\n    route /\n    run: sh -c 'echo $HOME.bak $foo.bar $web $port'\n  }\n}\n";
    compile_unrooted(source).expect("shell text that declares nothing still checks");
    assert_eq!(
        EnvRefs::lower("curl $HOME.bak $foo.bar").text,
        "curl $HOME.bak $foo.bar"
    );
}
