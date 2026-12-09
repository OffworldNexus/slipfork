//! Live stdio journey over the language server's `$env.KEY` reference sites. A live `$env.K` is a
//! reference to the `env` entry, an escaped `\$env.K` is plain text, and a `$env.K` inside
//! `env -S` is refused with the compiler's own diagnostic and `next:` remedy.

mod common;

use common::Client;
use serde_json::{Value, json};

const URI: &str = "file:///lab/EnvSites.Forkfile";
const SOURCE: &str = r#"# forkfile: 0.1

image app . {
  env {
    K = "value"
  }
  service live {
    port 8080
    run: echo $env.K
  }
  service escaped {
    port 8081
    run: echo \$env.K
  }
  service split {
    port 8082
    run: env -S "printf %s $env.K"
  }
}
"#;

/// A `textDocument` position request on [`URI`].
fn at(line: u32, character: u32) -> Value {
    json!({
        "textDocument": { "uri": URI },
        "position": { "line": line, "character": character },
    })
}

#[test]
fn escaped_and_env_split_sites_are_not_references_and_env_split_shows_the_refusal() {
    let mut client = Client::spawn();
    let initialize = client.request(
        "initialize",
        json!({ "processId": null, "rootUri": null, "capabilities": {} }),
    );
    assert!(initialize.get("capabilities").is_some(), "{initialize}");
    client.notify("initialized", json!({}));
    client.notify(
        "textDocument/didOpen",
        json!({ "textDocument": { "uri": URI, "languageId": "forkfile", "version": 1, "text": SOURCE } }),
    );

    let published = client.notification("textDocument/publishDiagnostics");
    let diagnostics = published["diagnostics"].as_array().expect("diagnostics");
    assert_eq!(diagnostics.len(), 1, "{published}");
    assert_eq!(diagnostics[0]["range"]["start"]["line"], json!(16));
    let message = diagnostics[0]["message"].as_str().expect("message");
    assert!(
        message.starts_with("`$env.K` inside `env -S` is split again by `env`\nnext: "),
        "{message}"
    );

    // The live site on line 8 is a reference: go-to lands on the `K` entry, hover names it.
    let definition = client.request("textDocument/definition", at(8, 17));
    assert_eq!(
        definition[0]["range"]["start"]["line"],
        json!(4),
        "{definition}"
    );
    let hover = client.request("textDocument/hover", at(8, 17));
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|value| value.contains("`$env.K`")),
        "{hover}"
    );

    // The escaped site (line 12) and the `env -S` site (line 16) are not references.
    for (line, character) in [(12, 17), (16, 28)] {
        let definition = client.request("textDocument/definition", at(line, character));
        assert_eq!(definition, Value::Null, "line {line}");
        let hover = client.request("textDocument/hover", at(line, character));
        assert_eq!(hover, Value::Null, "line {line}");
    }
    client.finish();
}
