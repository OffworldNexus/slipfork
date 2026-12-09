use super::*;

/// Parses a `Forkfile` whose one service runs `body`, and returns the source with that command.
fn run_command(body: &str) -> (String, Command) {
    let source = format!(
        "# forkfile: 0.1\n\nimage app . {{\n  service web {{\n    port 8080\n    run: {body}\n  }}\n}}\n"
    );
    let document = parse(&source).expect("the fixture parses");
    let Some(TopItem::Image(image)) = document.items.items.first() else {
        panic!("an image");
    };
    let Some(ImageItem::Service(service)) = image.body.items.first() else {
        panic!("a service");
    };
    let Some(hook) = service.body.items.iter().find_map(|item| match item {
        ServiceItem::Run(hook) => Some(hook),
        _ => None,
    }) else {
        panic!("a run command");
    };
    let HookBody::Inline(command) = &hook.body else {
        panic!("an inline run command");
    };
    (source, command.clone())
}

/// Each live site's key with the exact source text its span covers.
fn live_spans(source: &str, command: &Command) -> Vec<(String, String)> {
    command
        .live_env_refs()
        .iter()
        .map(|site| {
            let text = &source[site.span.start.offset..site.span.end.offset];
            (site.key.clone(), text.to_owned())
        })
        .collect()
}

#[test]
fn live_env_refs_list_each_bare_and_nested_site_with_its_exact_span() {
    let (source, command) = run_command(r#"echo $env.A sh -c "printf %s $env.B""#);
    assert_eq!(
        live_spans(&source, &command),
        [
            ("A".to_owned(), "$env.A".to_owned()),
            ("B".to_owned(), "$env.B".to_owned()),
        ]
    );
}

#[test]
fn an_escaped_site_is_plain_text_and_only_the_live_site_is_listed() {
    let (source, command) = run_command(r"echo \$env.B $env.A");
    assert_eq!(
        live_spans(&source, &command),
        [("A".to_owned(), "$env.A".to_owned())]
    );
}

#[test]
fn a_site_inside_env_split_is_not_listed_and_the_next_live_site_is() {
    let (source, command) = run_command(r#"env -S "printf %s $env.C"; echo $env.E"#);
    assert_eq!(
        live_spans(&source, &command),
        [("E".to_owned(), "$env.E".to_owned())]
    );
}
