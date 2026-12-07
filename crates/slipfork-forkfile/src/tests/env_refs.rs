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

#[test]
fn env_refs_plain_double_quoted_site_is_not_a_nested_script() {
    let lowered = EnvRefs::lower(r#"echo "$env.K""#);
    assert_eq!(lowered.text, r#"echo "${SLIPFORK_ENV_K}""#);

    let argument = EnvRefs::lower(r#"echo sh -c "$env.K""#);
    assert_eq!(argument.text, r#"echo sh -c "${SLIPFORK_ENV_K}""#);
}

#[test]
fn env_refs_nested_double_quoted_script_quotes_the_reference_for_the_inner_shell() {
    let lowered = EnvRefs::lower(r#"sh -c "printf %s $env.K > f""#);
    assert_eq!(
        lowered.text,
        r#"sh -c "printf %s \"\${SLIPFORK_ENV_K}\" > f""#
    );
    assert_eq!(lowered.keys, ["K"]);
}

#[test]
fn env_refs_nested_single_quoted_script_expands_in_the_inner_shell() {
    let lowered = EnvRefs::lower("sh -c 'printf %s $env.K > f'");
    assert_eq!(lowered.text, r#"sh -c 'printf %s "${SLIPFORK_ENV_K}" > f'"#);
}

#[test]
fn env_refs_nested_site_inside_inner_quotes_stays_inside_them() {
    let lowered = EnvRefs::lower(r#"sh -c "echo \"$env.K\"""#);
    assert_eq!(lowered.text, r#"sh -c "echo \"\${SLIPFORK_ENV_K}\"""#);
}

#[test]
fn env_refs_login_shell_c_flag_is_a_nested_script_too() {
    let lowered = EnvRefs::lower(r#"bash -lc "printf %s $env.K > f""#);
    assert_eq!(
        lowered.text,
        r#"bash -lc "printf %s \"\${SLIPFORK_ENV_K}\" > f""#
    );
}

#[test]
fn env_refs_wrapped_nested_script_quotes_the_reference_for_the_inner_shell() {
    let env = EnvRefs::lower(r#"env A=1 sh -c "printf '%s|' $env.K""#);
    assert_eq!(
        env.text,
        r#"env A=1 sh -c "printf '%s|' \"\${SLIPFORK_ENV_K}\"""#
    );
    let timeout = EnvRefs::lower(r#"timeout 5 sh -c "printf '%s|' $env.K""#);
    assert_eq!(
        timeout.text,
        r#"timeout 5 sh -c "printf '%s|' \"\${SLIPFORK_ENV_K}\"""#
    );
}

/// Pod variables the real-shell tests bind: `SLIPFORK_ENV_K` carries the value under test.
#[cfg(unix)]
const VALUES: [&str; 2] = ["a b;x", "x y;echo INJECTED"];

/// Runs a lowered command under `/bin/sh -c` with `SLIPFORK_ENV_K` set to `value`, returning stdout.
#[cfg(unix)]
fn run_lowered(command: &str, value: &str) -> String {
    let lowered = EnvRefs::lower(command);
    let output = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(&lowered.text)
        .env(EnvRefs::pod_name("K"), value)
        .output()
        .expect("/bin/sh must run");
    assert!(
        output.status.success(),
        "{command}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("stdout is UTF-8")
}

#[cfg(unix)]
#[test]
fn env_refs_wrapped_nested_script_is_one_word_in_a_real_shell() {
    for value in VALUES {
        assert_eq!(
            run_lowered(r#"env A=1 sh -c "printf '%s|' $env.K""#, value),
            format!("{value}|")
        );
        assert_eq!(
            run_lowered(r#"command sh -c "printf '%s|' $env.K""#, value),
            format!("{value}|")
        );
    }
}

#[cfg(unix)]
#[test]
fn env_refs_direct_site_is_one_word_in_a_real_shell() {
    for value in VALUES {
        assert_eq!(
            run_lowered("printf '%s|' $env.K", value),
            format!("{value}|"),
            "the value must not split or inject"
        );
    }
}

#[cfg(unix)]
#[test]
fn env_refs_nested_double_script_is_one_word_in_a_real_shell() {
    for value in VALUES {
        assert_eq!(
            run_lowered(r#"sh -c "printf '%s|' $env.K""#, value),
            format!("{value}|")
        );
    }
}

#[cfg(unix)]
#[test]
fn env_refs_nested_single_script_is_one_word_in_a_real_shell() {
    for value in VALUES {
        assert_eq!(
            run_lowered(r#"sh -c 'printf "%s|" $env.K'"#, value),
            format!("{value}|")
        );
    }
}

#[cfg(unix)]
#[test]
fn env_refs_nested_site_inside_inner_quotes_is_one_word_in_a_real_shell() {
    for value in VALUES {
        assert_eq!(
            run_lowered(r#"sh -c "printf '%s|' \"$env.K\"""#, value),
            format!("{value}|")
        );
    }
}
