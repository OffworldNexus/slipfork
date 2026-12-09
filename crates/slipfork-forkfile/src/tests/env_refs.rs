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

// The sudo forms below are text-only: `sudo` is not run in the lab. The same quote layer is run for
// real through `env -u N sh -c`, in `env_refs_env_option_argument_wrapper_is_one_word_in_a_real_shell`.
#[test]
fn env_refs_sudo_and_env_option_arguments_are_skipped_before_the_shell() {
    let sudo = EnvRefs::lower(r#"sudo -u u sh -c "printf '%s|' $env.K""#);
    assert_eq!(
        sudo.text,
        r#"sudo -u u sh -c "printf '%s|' \"\${SLIPFORK_ENV_K}\"""#
    );
    assert_eq!(sudo.keys, ["K"]);
    let clustered = EnvRefs::lower(r#"sudo -nu u sh -c "printf '%s|' $env.K""#);
    assert_eq!(
        clustered.text,
        r#"sudo -nu u sh -c "printf '%s|' \"\${SLIPFORK_ENV_K}\"""#
    );
    let long = EnvRefs::lower(r#"sudo --user u sh -c "printf '%s|' $env.K""#);
    assert_eq!(
        long.text,
        r#"sudo --user u sh -c "printf '%s|' \"\${SLIPFORK_ENV_K}\"""#
    );
    let attached = EnvRefs::lower(r#"sudo -uroot sh -c "printf '%s|' $env.K""#);
    assert_eq!(
        attached.text,
        r#"sudo -uroot sh -c "printf '%s|' \"\${SLIPFORK_ENV_K}\"""#
    );
    let env = EnvRefs::lower(r#"env -u N sh -c "printf '%s|' $env.K""#);
    assert_eq!(
        env.text,
        r#"env -u N sh -c "printf '%s|' \"\${SLIPFORK_ENV_K}\"""#
    );
}

#[test]
fn env_refs_timeout_option_arguments_are_skipped_before_the_shell() {
    let kill_after = EnvRefs::lower(r#"timeout -k 1 5 sh -c "printf '%s|' $env.K""#);
    assert_eq!(
        kill_after.text,
        r#"timeout -k 1 5 sh -c "printf '%s|' \"\${SLIPFORK_ENV_K}\"""#
    );
    assert_eq!(kill_after.keys, ["K"]);
    let signal = EnvRefs::lower(r#"timeout -s KILL 5 sh -c "printf '%s|' $env.K""#);
    assert_eq!(
        signal.text,
        r#"timeout -s KILL 5 sh -c "printf '%s|' \"\${SLIPFORK_ENV_K}\"""#
    );
    let long =
        EnvRefs::lower(r#"timeout --kill-after=1 --foreground 5 sh -c "printf '%s|' $env.K""#);
    assert_eq!(
        long.text,
        r#"timeout --kill-after=1 --foreground 5 sh -c "printf '%s|' \"\${SLIPFORK_ENV_K}\"""#
    );
}

/// `timeout` option recognition is pure text: no process is spawned, so every platform runs it.
#[test]
fn env_refs_timeout_option_words_are_skipped_before_the_shell() {
    for command in [
        r#"timeout 5 sh -c "printf '%s|' $env.K""#,
        r#"timeout -k 1 5 sh -c "printf '%s|' $env.K""#,
        r#"timeout -s KILL 5 sh -c "printf '%s|' $env.K""#,
        r#"timeout --kill-after=1 --foreground 5 sh -c "printf '%s|' $env.K""#,
        r#"timeout --signal KILL -v 5 sh -c "printf '%s|' $env.K""#,
    ] {
        let lowered = EnvRefs::lower(command);
        assert!(
            lowered
                .text
                .ends_with(r#"sh -c "printf '%s|' \"\${SLIPFORK_ENV_K}\"""#),
            "{command}: {}",
            lowered.text
        );
        assert_eq!(lowered.keys, ["K"]);
    }
}

/// `nohup` and `exec` exist on macOS and Linux alike, so this runs the quote layer for real on
/// every unix host, through wrapper words the scanner already skips.
#[cfg(unix)]
#[test]
fn env_refs_nohup_and_exec_wrappers_are_one_word_in_a_real_shell() {
    for value in VALUES {
        assert_eq!(
            run_lowered(r#"nohup sh -c "printf '%s|' $env.K""#, value),
            format!("{value}|")
        );
        assert_eq!(
            run_lowered(r#"exec sh -c "printf '%s|' $env.K""#, value),
            format!("{value}|")
        );
    }
}

#[cfg(unix)]
#[test]
fn env_refs_env_option_argument_wrapper_is_one_word_in_a_real_shell() {
    for value in VALUES {
        assert_eq!(
            run_lowered(r#"env -u N sh -c "printf '%s|' $env.K""#, value),
            format!("{value}|")
        );
        assert_eq!(
            run_lowered(r#"env -uN sh -c "printf '%s|' $env.K""#, value),
            format!("{value}|")
        );
    }
}

#[test]
fn env_refs_escaped_site_stays_as_written_and_binds_no_key() {
    let lowered = EnvRefs::lower(r#"echo \$env.K "\$env.K" sh -c "echo \$env.K""#);
    assert_eq!(
        lowered.text,
        r#"echo \$env.K "\$env.K" sh -c "echo \$env.K""#
    );
    assert!(lowered.keys.is_empty());
}

#[cfg(unix)]
#[test]
fn env_refs_escaped_site_prints_its_text_in_a_real_shell() {
    for value in VALUES {
        assert_eq!(run_lowered(r"printf '%s|' \$env.K", value), "$env.K|");
        assert_eq!(run_lowered(r#"printf '%s|' "\$env.K""#, value), "$env.K|");
        assert_eq!(
            run_lowered(r"printf '%s|' \\$env.K", value),
            format!("\\{value}|"),
            "an escaped backslash leaves the site live"
        );
    }
}

#[test]
fn env_refs_env_split_site_is_never_bound_as_one_word() {
    let lowered = EnvRefs::lower(r#"env -S "printf %s $env.K""#);
    assert_eq!(lowered.text, r#"env -S "printf %s $env.K""#);
    assert!(lowered.keys.is_empty());
    let nested = EnvRefs::lower(r#"sh -c "env -S \"printf %s $env.K\"""#);
    assert_eq!(nested.text, r#"sh -c "env -S \"printf %s $env.K\"""#);
    assert!(nested.keys.is_empty());
}

#[test]
fn env_split_site_is_refused_at_check_time_with_a_location_and_one_remedy() {
    let source = "# forkfile: 0.1\n\nimage backend . {\n  service web {\n    port 3000\n    route /\n    run: env -S \"printf %s $env.K\"\n  }\n}\n";
    let diags = crate::compile_unrooted(source).expect_err("`$env.K` inside `env -S` is refused");
    assert_eq!(diags.len(), 1, "{diags:?}");
    let span = diags.items[0].span;
    assert_eq!(&source[span.start.offset..span.end.offset], "$env.K");
    assert_eq!(span.end.col, 34, "the refusal span covers all of `$env.K`");
    let rendered = diags.render(source);
    assert!(
        rendered.starts_with("Forkfile:7:28\n    run: env -S \"printf %s $env.K\"\n"),
        "{rendered}"
    );
    assert!(
        rendered.ends_with(
            "`$env.K` inside `env -S` is split again by `env`\nnext: pass the value as a separate argument or an env entry instead of inside the -S string"
        ),
        "{rendered}"
    );
}

#[test]
fn env_without_split_still_compiles_a_site_in_its_nested_shell() {
    let source = "# forkfile: 0.1\n\nimage backend . {\n  service web {\n    port 3000\n    route /\n    run: env -i sh -c \"printf %s $env.K\"\n  }\n}\n";
    crate::compile_unrooted(source).expect("only `env -S` splits its argument again");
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
