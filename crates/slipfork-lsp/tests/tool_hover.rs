//! Live stdio journey over the `@<tool>` hover. Hovering an auto-prequel tool names every lockfile its
//! workspace may carry, read from the compiler's prequel table: `@bun` names both `bun.lock` and
//! `bun.lockb`, and `@uv` names only `uv.lock`.

mod common;

use common::Client;
use serde_json::{Value, json};

const URI: &str = "file:///lab/ToolHover.Forkfile";
const SOURCE: &str = r#"# forkfile: 0.1

image app . {
  service web {
    port 8080
    pre-deploy: @bun install
    run: node server.js
  }
  service api {
    port 8081
    pre-deploy: @uv sync
    run: @uv run uvicorn app:app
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

/// The markdown body of a hover reply.
fn hover_text(hover: &Value) -> &str {
    hover["contents"]["value"]
        .as_str()
        .unwrap_or_else(|| panic!("a hover with markdown contents: {hover}"))
}

#[test]
fn tool_hover_names_every_accepted_lockfile_of_the_tool() {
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
    let _ = client.notification("textDocument/publishDiagnostics");

    // Line 5 is `pre-deploy: @bun install`; column 17 is inside `@bun`.
    let bun = client.request("textDocument/hover", at(5, 17));
    let bun_text = hover_text(&bun);
    assert!(
        bun_text.contains("**`@bun`**") && bun_text.contains("Install: `bun install`"),
        "{bun}"
    );
    assert!(
        bun_text.contains("Workspace lockfile: `bun.lock` or `bun.lockb`"),
        "@bun must name both accepted lockfiles, preferred first: {bun}"
    );

    // Line 10 is `pre-deploy: @uv sync`; column 17 is inside `@uv`.
    let uv = client.request("textDocument/hover", at(10, 17));
    let uv_text = hover_text(&uv);
    assert!(
        uv_text.contains("Workspace lockfile: `uv.lock`"),
        "@uv names its one lockfile: {uv}"
    );
    assert!(
        !uv_text.contains("bun"),
        "@uv must not name another tool's lockfile: {uv}"
    );

    client.finish();
}
