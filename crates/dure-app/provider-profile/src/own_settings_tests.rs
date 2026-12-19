//! Each group of settings, changed in the home, in the account, in both,
//! removed in either, and with nothing known of the last launch.

use super::own_settings::{CODEX_CONFIG, CODEX_HOOKS, digests};

/// What an account gets: what the home had at the last launch (none: not
/// known), what it has now, and what the account has.
fn merged(last: Option<&str>, home: &str, account: &str) -> String {
    let parse = |text: &str| toml::Value::Table(toml::from_str(text).unwrap());
    let last = last.map(|last| digests(&parse(last)));
    let merged = CODEX_CONFIG.merge(&parse(home), &parse(account), last.as_ref());
    toml::to_string(&merged).unwrap()
}

/// [`merged`] for a file that has at most this one setting.
fn one(last: Option<&str>, home: &str, account: &str) -> String {
    merged(last, home, account).trim().to_string()
}

const OLD: &str = "[mcp_servers.demo]\ncommand = \"old\"\n";
const NEW: &str = "[mcp_servers.demo]\ncommand = \"new\"\n";
const OTHER: &str = "[mcp_servers.demo]\ncommand = \"other\"\n";

/// The account's own: a server as a whole, and a single value.
#[test]
fn a_setting_changed_in_the_account_stays_and_any_other_follows_the_home() {
    let model = |name: &str| format!("model = \"{name}\"\n");
    let servers = [OLD, NEW, OTHER].map(String::from);
    for [old, new, other] in [servers, ["old", "new", "other"].map(model)] {
        let last = Some(old.as_str());
        let cases = [
            ("nothing changed", last, &*old, &*old, &*old),
            ("changed in the home", last, &new, &old, &new),
            ("changed in the account", last, &old, &new, &new),
            ("changed in both", last, &new, &other, &other),
            ("added in the home", Some(""), &new, "", &new),
            ("added in the account", Some(""), "", &new, &new),
            ("removed in the home", last, "", &old, ""),
            ("removed in the account", last, &old, "", ""),
            (
                "removed in the account, changed in the home",
                last,
                &new,
                "",
                "",
            ),
            (
                "removed in the home, changed in the account",
                last,
                "",
                &new,
                &new,
            ),
            ("set to the home's again", Some(&new), &new, &new, &new),
            ("nothing known, both have it", None, &new, &other, &new),
            (
                "nothing known, only the account has it",
                None,
                "",
                &new,
                &new,
            ),
            ("nothing known, only the home has it", None, &new, "", &new),
        ];
        for (case, last, home, account, wanted) in cases {
            assert_eq!(one(last, home, account), wanted.trim(), "{case}");
        }
    }
}

/// Half a server from one file never meets half from the other.
#[test]
fn a_server_is_one_value() {
    let server = |command: &str, token: &str| {
        format!(
            "[mcp_servers.demo]\ncommand = \"{command}\"\n\n[mcp_servers.demo.env]\nTOKEN = \"{token}\"\n"
        )
    };
    let last = server("a", "1");
    assert_eq!(
        one(Some(&last), &server("b", "1"), &server("a", "2")),
        server("a", "2").trim()
    );
    // Without its token it is another one, too.
    let bare = "[mcp_servers.demo]\ncommand = \"a\"\n";
    assert_eq!(one(Some(&last), &server("b", "1"), bare), bare.trim());
}

/// What a person never asked to be shared stays out of the home's way: each
/// setting is decided for itself.
#[test]
fn one_change_in_the_account_holds_nothing_else_back() {
    let last = "model = \"a\"\n[tui]\ntheme = \"a\"\n[mcp_servers.one]\ncommand = \"a\"\n";
    let home = "model = \"b\"\n[tui]\ntheme = \"b\"\n[mcp_servers.one]\ncommand = \"b\"\n";
    let account = "model = \"a\"\n[tui]\ntheme = \"mine\"\n[mcp_servers.one]\ncommand = \"a\"\n[mcp_servers.two]\ncommand = \"mine\"\n";
    assert_eq!(
        merged(Some(last), home, account),
        merged(
            None,
            "model = \"b\"\n[tui]\ntheme = \"mine\"\n[mcp_servers.one]\ncommand = \"b\"\n[mcp_servers.two]\ncommand = \"mine\"\n",
            "",
        )
    );
}

/// An empty table is there because somebody wrote it.
#[test]
fn an_empty_table_stays_where_one_was_written() {
    for table in [
        "[features]",
        "[mcp_servers.demo]\ncommand = \"a\"\n\n[mcp_servers.demo.env]",
    ] {
        assert_eq!(one(None, table, ""), table);
        assert_eq!(one(Some(""), table, table), table);
    }
    let server = "[mcp_servers.demo]\ncommand = \"a\"\n\n[mcp_servers.demo.env]";
    assert_eq!(one(Some(""), "", server), server);
}

/// Every limit: (its place, strictest to loosest).
const LIMITS: &[(&str, &[&str])] = &[
    ("approval_policy", &["\"untrusted\"", "\"on-request\""]),
    ("allow_symlinked_codex_home", &["false", "true"]),
    ("allow_login_shell", &["false", "true"]),
    (
        "web_search",
        &["\"disabled\"", "\"cached\"", "\"indexed\"", "\"live\""],
    ),
    ("profiles.work.web_search", &["\"disabled\"", "\"live\""]),
    ("apps.mail.tools.send.enabled", &["false", "true"]),
    (
        "apps.mail.links.one.approvals_reviewer",
        &["\"user\"", "\"auto_review\""],
    ),
    ("approvals_reviewer", &["\"user\"", "\"auto_review\""]),
    (
        "sandbox_mode",
        &[
            "\"read-only\"",
            "\"workspace-write\"",
            "\"danger-full-access\"",
        ],
    ),
    ("sandbox_workspace_write.network_access", &["false", "true"]),
    (
        "sandbox_workspace_write.exclude_slash_tmp",
        &["true", "false"],
    ),
    (
        "sandbox_workspace_write.writable_roots",
        &["[]", "[\"/a\"]", "[\"/b\", \"/a\"]"],
    ),
    ("notice.hide_full_access_warning", &["false", "true"]),
    (
        "mcp_servers.demo.default_tools_approval_mode",
        &["\"prompt\"", "\"auto\"", "\"approve\""],
    ),
    (
        "mcp_servers.demo.tools.write.approval_mode",
        &["\"prompt\"", "\"auto\"", "\"approve\""],
    ),
    (
        "apps.mail.tools.send.approval_mode",
        &["\"prompt\"", "\"approve\""],
    ),
    (
        "profiles.work.approval_policy",
        &["\"untrusted\"", "\"never\""],
    ),
    (
        "profiles.work.sandbox_mode",
        &["\"read-only\"", "\"danger-full-access\""],
    ),
];

/// A file with `limit` set to `value`, and the server some limits belong to.
fn limited(limit: &str, value: Option<&str>) -> String {
    let server = "mcp_servers.demo.command = \"a\"\n";
    value.map_or(server.into(), |value| {
        format!("{limit} = {value}\n{server}")
    })
}

#[test]
fn a_limit_follows_the_home_and_only_a_stricter_one_of_the_account_stays() {
    for (limit, values) in LIMITS {
        let same = |text: &str| merged(None, text, text);
        let check = |case: &str, last: Option<&str>, home, account, wanted| {
            let last = last.map(|last| limited(limit, (!last.is_empty()).then_some(last)));
            assert_eq!(
                merged(
                    last.as_deref(),
                    &limited(limit, home),
                    &limited(limit, account)
                ),
                same(&limited(limit, wanted)),
                "{limit}: {case}"
            );
        };
        let strict = values[0];
        for loose in &values[1..] {
            let (s, l) = (Some(strict), Some(*loose));
            check("tightened in the home", l, s, l, s);
            check("loosened in the home", s, l, s, l);
            check(
                "set in the home, unset in the account",
                Some(""),
                l,
                None,
                l,
            );
            check("tightened in the account", l, l, s, s);
            check("loosened in the account", s, s, l, s);
            check(
                "loosened in the account, unset in the home",
                Some(""),
                None,
                l,
                None,
            );
            check("removed in the home", l, None, l, None);
            check("removed in the account", s, s, None, s);
            check(
                "tightened in the account, removed in the home",
                l,
                None,
                s,
                {
                    // An empty list allows no more than none.
                    (*limit != "sandbox_workspace_write.writable_roots").then_some(strict)
                },
            );
            check("nothing known, stricter in the home", None, s, l, s);
            check("nothing known, stricter in the account", None, l, s, l);
            check("nothing known, only in the account", None, None, l, None);
        }
        for (stricter, looser) in values.iter().zip(&values[1..]) {
            let (s, l) = (Some(*stricter), Some(*looser));
            check("a step stricter in the account", Some(""), l, s, s);
            check("a step looser in the account", Some(""), s, l, s);
        }
    }
}

/// Nobody can tell which of two is stricter, so the home's counts.
#[test]
fn a_limit_without_an_order_is_always_the_homes() {
    for (limit, one_value, another) in [
        ("default_permissions", "\":read-only\"", "\":workspace\""),
        ("permissions.mine.filesystem", "\"a\"", "\"b\""),
        ("permissions.mine.unknown", "1", "2"),
        ("auto_review.policy", "\"a\"", "\"b\""),
        (
            "approval_policy",
            "{ granular = { rules = true } }",
            "\"never\"",
        ),
        ("approval_policy", "\"never\"", "\"a-later-one\""),
        ("sandbox_workspace_write.unknown", "1", "2"),
        ("features.guardian_approval", "true", "false"),
        ("features.network_proxy.enabled", "true", "false"),
        (
            "mcp_servers.demo.default_tools_approval_mode",
            "\"auto\"",
            "\"writes\"",
        ),
        ("approval_policy", "\"on-request\"", "\"never\""),
        ("hooks.PermissionRequest", "[1]", "[2]"),
        ("hooks.Stop", "[1]", "[2]"),
        ("features.hooks", "true", "false"),
        ("features.credential_masking", "true", "false"),
        ("features.standalone_web_search", "true", "false"),
        ("tools.web_search.allowed_domains", "[\"a\"]", "[\"b\"]"),
        ("shell_environment_policy.inherit", "\"core\"", "\"all\""),
        ("shell_environment_policy.set.A", "\"1\"", "\"2\""),
        ("features.browser_use_full_cdp_access", "true", "false"),
        ("features.use_legacy_landlock", "true", "false"),
        ("features.prefer_mxc", "true", "false"),
        ("features.tool_call_mcp_elicitation", "true", "false"),
        ("profiles.work.features.guardian_approval", "true", "false"),
        (
            "profiles.work.windows.sandbox",
            "\"elevated\"",
            "\"unelevated\"",
        ),
        ("windows.sandbox", "\"elevated\"", "\"unelevated\""),
        ("profile", "\"work\"", "\"loose\""),
        ("computer_use.default_app_access", "\"allow\"", "\"deny\""),
        (
            "browser_use.default_origin_policy.uploads",
            "\"allow\"",
            "\"deny\"",
        ),
    ] {
        for (home, account) in [(one_value, another), (another, one_value)] {
            let home = limited(limit, Some(home));
            let account = limited(limit, Some(account));
            let none = limited(limit, None);
            for last in [Some(&home), Some(&none), None] {
                let last = last.map(String::as_str);
                assert_eq!(
                    merged(last, &home, &account),
                    merged(None, &home, &home),
                    "{limit}"
                );
                assert_eq!(
                    merged(last, &none, &account),
                    merged(None, &none, &none),
                    "{limit}"
                );
            }
        }
    }
}

#[test]
fn a_folder_the_home_does_not_trust_is_not_trusted_in_the_account() {
    let folder = |level: &str| format!("[projects.\"/a\"]\ntrust_level = \"{level}\"\n");
    let (trusted, untrusted) = (folder("trusted"), folder("untrusted"));
    for (case, last, home, account, wanted) in [
        ("trusted in the account", Some(""), "", &*trusted, &*trusted),
        (
            "trusted in the account, not in the home",
            Some(&*untrusted),
            &untrusted,
            &trusted,
            &untrusted,
        ),
        (
            "not trusted in the account",
            Some(&*trusted),
            &trusted,
            &untrusted,
            &untrusted,
        ),
        (
            "no longer untrusted in the home",
            Some(&*untrusted),
            "",
            &untrusted,
            "",
        ),
        (
            "newly untrusted in the home",
            Some(&*trusted),
            &untrusted,
            &trusted,
            &untrusted,
        ),
        ("nothing known", None, &untrusted, &trusted, &untrusted),
        (
            "nothing known, only in the account",
            None,
            "",
            &untrusted,
            &untrusted,
        ),
    ] {
        assert_eq!(one(last, home, account), wanted.trim(), "{case}");
    }
}

/// An approval of one tool is a limit. It neither stays nor keeps the server
/// from following the home.
#[test]
fn an_approved_tool_does_not_make_a_server_the_accounts_own() {
    let last = OLD;
    let account = format!("{OLD}[mcp_servers.demo.tools.write]\napproval_mode = \"approve\"\n");
    assert_eq!(one(Some(last), NEW, &account), NEW.trim());
    assert_eq!(one(Some(last), "", &account), "");
    // A stricter one stays, but not without its server.
    let strict = account.replace("approve\"", "prompt\"");
    assert!(merged(Some(last), NEW, &strict).contains("approval_mode = \"prompt\""));
    assert_eq!(one(Some(last), "", &strict), "");
}

/// Dure's own server names a program of one release. An account in which a
/// person switched it off gets the next release's all the same.
#[test]
fn dures_own_server_follows_every_update() {
    let server =
        |release: &str| format!("[mcp_servers.dure-orchestration]\ncommand = \"{release}\"\n");
    let off = |release: &str| format!("{}enabled = false\n", server(release));
    let last = server("1");
    assert_eq!(one(Some(&last), &server("2"), &last), server("2").trim());
    assert_eq!(one(Some(&last), &server("2"), &off("1")), off("2").trim());
    assert_eq!(
        one(Some(&last), &server("2"), ""),
        "",
        "removed in the account"
    );
    for account in [last.clone(), off("1")] {
        assert_eq!(one(Some(&last), "", &account), "", "removed in the home");
    }
}

/// What the home allows its own server says nothing of another one that the
/// account has under that name. What it forbids does.
#[test]
fn an_approval_in_the_home_is_not_for_another_server_of_the_account() {
    let mode = |mode: &str| format!("default_tools_approval_mode = \"{mode}\"\n");
    for (home_mode, wanted) in [("approve", String::new()), ("prompt", mode("prompt"))] {
        let home = format!("{OLD}{}", mode(home_mode));
        assert_eq!(
            one(Some(&home), &home, OTHER),
            format!("{OTHER}{wanted}").trim()
        );
    }
}

/// Nor does a home's later approval reach it, whatever mode it had.
#[test]
fn an_accounts_own_server_keeps_the_stricter_mode() {
    let with =
        |server: &str, mode: &str| format!("{server}default_tools_approval_mode = \"{mode}\"\n");
    for (last, home, account, wanted) in [
        ("prompt", "approve", "prompt", "prompt"),
        ("approve", "prompt", "approve", "prompt"),
        ("approve", "approve", "approve", "approve"),
        ("prompt", "prompt", "approve", "prompt"),
    ] {
        assert_eq!(
            one(
                Some(&with(OLD, last)),
                &with(OLD, home),
                &with(OTHER, account)
            ),
            with(OTHER, wanted).trim()
        );
    }
}

/// Codex goes by the folder itself before the one around it.
#[test]
fn an_account_trusts_nothing_inside_a_folder_the_home_does_not_trust() {
    let folder =
        |path: &str, level: &str| format!("[projects.\"{path}\"]\ntrust_level = \"{level}\"\n");
    let outer = folder("/a", "untrusted");
    let inner = folder("/a/b/c", "trusted");
    let both = format!("{outer}\n{inner}");
    assert_eq!(one(Some(&outer), &outer, &both), outer.trim());
    // The home's own answer for it, or for one in between, counts.
    assert_eq!(one(Some(&both), &both, &both), both.trim());
    let between = format!("{outer}\n{}", folder("/a/b", "trusted"));
    let all = format!("{between}\n{inner}");
    assert_eq!(one(Some(&between), &between, &all), all.trim());
    // So does the account's, when it is the stricter one.
    let stricter = format!(
        "{}\n{}",
        folder("/a", "trusted"),
        folder("/a/b", "untrusted")
    );
    let trusted = folder("/a", "trusted");
    assert_eq!(one(Some(&trusted), &trusted, &stricter), stricter.trim());
}

/// A name somebody chose can be that of a limit, or of a table of such names,
/// and changes nothing.
#[test]
fn a_chosen_name_says_nothing() {
    let server = |name: &str| {
        format!(
            "[mcp_servers.{name}]\ncommand = \"a\"\n\n[mcp_servers.{name}.env]\npermissions = \"mine\"\n"
        )
    };
    for name in ["demo", "permissions", "sandbox_mode", "tools", "env"] {
        assert_eq!(one(Some(""), "", &server(name)), server(name).trim());
        let changed = server(name).replace("mine", "theirs");
        assert_eq!(
            one(Some(&server(name)), &server(name), &changed),
            changed.trim()
        );
    }
    for kept in [
        "[projects.approval_policy]\ntrust_level = \"trusted\"\n",
        "[agents.auto_review]\ndescription = \"mine\"\n",
    ] {
        assert_eq!(one(Some(""), "", kept), kept.trim());
    }
    for (loosened, left) in [
        (
            "[mcp_servers.demo]\ncommand = \"a\"\n[mcp_servers.demo.tools.projects]\napproval_mode = \"approve\"\n",
            "[mcp_servers.demo]\ncommand = \"a\"",
        ),
        (
            "[mcp_servers.tools]\ncommand = \"a\"\ndefault_tools_approval_mode = \"approve\"\n",
            "[mcp_servers.tools]\ncommand = \"a\"",
        ),
        (
            "[profiles.apps]\nmodel = \"a\"\napproval_policy = \"never\"\n",
            "[profiles.apps]\nmodel = \"a\"",
        ),
    ] {
        assert_eq!(one(Some(""), "", loosened), left);
    }
}

/// Codex refuses a file with both of these, or with half of one.
#[test]
fn a_mix_codex_refuses_is_never_written() {
    let exporter = |token: &str| {
        format!(
            "[otel.exporter.otlp-http]\nendpoint = \"a\"\n\n[otel.exporter.otlp-http.headers]\ntoken = \"{token}\"\n"
        )
    };
    let (last, account) = (exporter("1"), exporter("2"));
    assert_eq!(one(Some(&last), "", &account), account.trim());
}

/// Codex refuses a file that names a provider or a profile it doesn't have.
#[test]
fn what_a_setting_names_comes_along() {
    let provider = "[model_providers.mine]\nname = \"a\"\n";
    let chosen = format!("model_provider = \"mine\"\n\n{provider}");
    // Chosen in the account, then gone from the home.
    assert_eq!(one(Some(provider), "", &chosen), chosen.trim());
    // Chosen in the home, gone from the account.
    assert_eq!(one(Some(&chosen), &chosen, ""), "");
    let only_chosen = "model_provider = \"mine\"\n";
    assert_eq!(one(Some(&chosen), &chosen, only_chosen), chosen.trim());

    let profile = "profile = \"work\"\n\n[profiles.work]\nmodel = \"a\"\n";
    assert_eq!(
        one(Some(profile), profile, "profile = \"work\"\n"),
        profile.trim()
    );
}

#[test]
fn hooks_are_the_homes() {
    let parse = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
    let last = parse(r#"{"hooks":{"Stop":[1]}}"#);
    let home = parse(r#"{"hooks":{"Stop":[2]}}"#);
    let account = parse(r#"{"hooks":{"Stop":[1],"PreToolUse":[3]},"mine":1}"#);
    for last in [Some(digests(&last)), None] {
        assert_eq!(CODEX_HOOKS.merge(&home, &account, last.as_ref()), home);
    }
}
