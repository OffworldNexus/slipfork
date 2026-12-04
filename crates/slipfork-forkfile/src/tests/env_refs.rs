use super::*;

#[test]
fn env_refs_lower_each_site_into_one_shell_word() {
    let bare = EnvRefs::lower("serve --origin $env.DOCS_ORIGIN --port $port");
    assert_eq!(
        bare.text,
        "serve --origin \"${SLIPFORK_ENV_DOCS_ORIGIN}\" --port $port"
    );
    assert_eq!(bare.keys, ["DOCS_ORIGIN"]);

    let double = EnvRefs::lower("echo \"$env.DOCS_ORIGIN\" $env.DOCS_ORIGIN");
    assert_eq!(
        double.text,
        "echo \"${SLIPFORK_ENV_DOCS_ORIGIN}\" \"${SLIPFORK_ENV_DOCS_ORIGIN}\""
    );
    assert_eq!(double.keys, ["DOCS_ORIGIN"], "a repeated key is bound once");

    let single = EnvRefs::lower("printf '%s' '$env.DOCS_ORIGIN'");
    assert_eq!(
        single.text,
        "printf '%s' ''\"${SLIPFORK_ENV_DOCS_ORIGIN}\"''"
    );
}

#[test]
fn env_refs_leave_text_without_sites_untouched() {
    let plain = EnvRefs::lower("sh -c 'cost=$5; echo $HOME'");
    assert_eq!(plain.text, "sh -c 'cost=$5; echo $HOME'");
    assert!(plain.keys.is_empty());
}
