//! Each group of settings, changed in the home, in the account, in both,
//! removed in either, and with nothing known of the last launch.

use super::own_settings::{CLAUDE_SETTINGS, CODEX_CONFIG, CODEX_HOOKS, Merged, digests};
use serde_json::{Value, json};

/// What an account gets: what the home had at the last launch (none: not
/// known), what it has now, and what the account has.
fn merged(last: Option<&str>, home: &str, account: &str) -> String {
    let parse = |text: &str| toml::Value::Table(toml::from_str(text).unwrap());
    let last = last.map(|last| digests(&parse(last)));
    let merged = CODEX_CONFIG.merge(&parse(home), &parse(account), last.as_ref(), &[]);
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
            "nothing known, newly trusted in the home",
            None,
            &trusted,
            &untrusted,
            &untrusted,
        ),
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

/// What a Codex account gets in its `hooks.json`: from the home at the last
/// launch, when that is known, the home now and its own.
fn hooks(last: Option<&Value>, home: &Value, account: &Value) -> Value {
    let of = |groups: &Value| json!({"hooks": {"Stop": groups}});
    let last = last.map(|last| digests(&of(last)));
    let merged = CODEX_HOOKS.merge(&of(home), &of(account), last.as_ref(), &[]);
    merged["hooks"]["Stop"].clone()
}

fn hook(command: &str) -> Value {
    json!({"hooks": [{"type": "command", "command": command}]})
}

#[test]
fn a_hook_added_in_the_account_stands_after_the_homes() {
    let [one, two, old, own] = ["one", "two", "old", "own"].map(hook);
    for (last, home, account, merged) in [
        (
            json!([one]),
            json!([one]),
            json!([one, own]),
            json!([one, own]),
        ),
        (
            json!([one]),
            json!([one]),
            json!([own, one]),
            json!([one, own]),
        ),
        (
            json!([one]),
            json!([one, two]),
            json!([one, own]),
            json!([one, two, own]),
        ),
        (
            json!([old]),
            json!([one]),
            json!([old, own]),
            json!([one, own]),
        ),
        (json!([one]), json!([]), json!([one, own]), json!([own])),
        // Nothing of the home's goes: Codex has a switch for that.
        (
            json!([one, two]),
            json!([one, two]),
            json!([two]),
            json!([one, two]),
        ),
    ] {
        assert_eq!(hooks(Some(&last), &home, &account), merged);
        // An old one of the home's would look like the account's own.
        assert_eq!(hooks(None, &home, &account), home);
    }
}

#[test]
fn a_hook_the_home_has_as_well_runs_once() {
    let with = |matcher: &str, commands: &[&str]| {
        let hooks = commands
            .iter()
            .map(|it| json!({"type": "command", "command": it}));
        json!({"matcher": matcher, "hooks": hooks.collect::<Vec<_>>()})
    };
    let mut slower = hook("one");
    slower["hooks"][0]["timeout"] = json!(60);
    for (home, own, added) in [
        (hook("one"), slower, None),
        (hook("one"), with("*", &["one"]), None),
        (with("", &["one", "two"]), hook("two"), None),
        (
            with("Bash", &["one"]),
            with("Bash", &["one", "own"]),
            Some(with("Bash", &["own"])),
        ),
        (
            with("Bash", &["one"]),
            with("Edit", &["one"]),
            Some(with("Edit", &["one"])),
        ),
    ] {
        let last = json!([home]);
        let mut merged = vec![home.clone()];
        merged.extend(added);
        assert_eq!(
            hooks(Some(&last), &last, &json!([home, own])),
            json!(merged)
        );
    }
}

/// `PermissionRequest` can answer for a person, `PreToolUse` can change a
/// command after the home's hooks have seen it, and Dure doesn't know others.
#[test]
fn hooks_that_decide_for_a_person_are_the_homes() {
    let own = hook("own");
    for (event, stays) in [
        ("Interrupt", true),
        ("PermissionRequest", false),
        ("PostCompact", true),
        ("PostModelRequest", false),
        ("PostToolUse", true),
        ("PreCompact", true),
        ("PreModelRequest", false),
        ("PreToolUse", false),
        ("SessionEnd", true),
        ("SessionStart", true),
        ("Stop", true),
        ("SubagentStart", true),
        ("SubagentStop", true),
        ("UserPromptSubmit", true),
        ("Later", false),
    ] {
        for home in [
            json!({"hooks": {}}),
            json!({"hooks": {event: [hook("home")]}}),
        ] {
            let mut account = home.clone();
            let groups = &mut account["hooks"][event];
            let mut all = groups.as_array().cloned().unwrap_or_default();
            all.push(own.clone());
            *groups = json!(all);
            let last = digests(&home);
            let wanted = if stays { &account } else { &home };
            assert_eq!(
                &CODEX_HOOKS.merge(&home, &account, Some(&last), &[]),
                wanted,
                "{event}"
            );

            // The same in `config.toml`.
            let toml = |value: &Value| toml::Value::try_from(value).unwrap();
            let merged = CODEX_CONFIG.merge(&toml(&home), &toml(&account), Some(&last), &[]);
            assert_eq!(merged, toml(wanted), "{event}");

            // An account that can't be written starts with no other hooks.
            let files = [&home, &account].map(|it| it.to_string().into_bytes());
            let starts =
                CODEX_HOOKS.has_every_limit::<Value>(&files[0], &files[1], Some(&last), &[]);
            assert_eq!(starts, stays, "{event}");
        }
    }
    // Anything else in the file is the home's as well.
    let home = json!({"hooks": {"Stop": [hook("home")]}});
    for account in [
        json!({"hooks": 1}),
        json!({"hooks": {"Stop": 1}, "mine": 1}),
    ] {
        let last = digests(&home);
        assert_eq!(CODEX_HOOKS.merge(&home, &account, Some(&last), &[]), home);
    }
}

/// What Codex 0.178 answered for a hook beside one of the home's: whether it
/// still had the home's. Over a hook it can't read it leaves out the whole file.
#[test]
fn a_hook_codex_cannot_read_never_joins_the_homes() {
    let answers: Value = serde_json::from_str(include_str!("codex_hooks_tests.json")).unwrap();
    let home = json!([hook("home")]);
    let joins = |own: &Value| {
        let merged = hooks(Some(&home), &home, &json!([hook("home"), own]));
        assert!(
            merged == home || merged == json!([hook("home"), own]),
            "{merged}"
        );
        merged != home
    };
    for own in answers["refused"].as_array().unwrap() {
        assert!(!joins(own), "{own}");
    }
    // Dure may leave out more: what Codex skips, and what it ignores.
    let taken = answers["taken"].as_array().unwrap();
    let left_out: Vec<_> = taken.iter().filter(|own| !joins(own)).collect();
    let expected = [
        json!({}),
        json!({"hooks": []}),
        json!({"hooks": [{"type": "command", "command": "mine"}], "later": 1}),
        json!({"hooks": [{"type": "command", "command": ""}]}),
        json!({"hooks": [{"type": "command", "command": "mine", "later": 1}]}),
        json!({"hooks": [{"type": "prompt", "prompt": "x"}]}),
        json!({"hooks": [{"type": "agent"}]}),
    ];
    assert_eq!(left_out, expected.iter().collect::<Vec<_>>());
}

/// What a Claude account gets: the home's settings at the last launch, its own
/// now, and the account's.
fn claude(last: Option<&Value>, home: &Value, account: &Value) -> Value {
    CLAUDE_SETTINGS.merge(home, account, last.map(digests).as_ref(), &[])
}

/// `value` at `place` of an otherwise empty file, and no setting for null.
fn at(place: &str, value: Value) -> Value {
    if value.is_null() {
        return json!({});
    }
    place
        .rsplit('.')
        .fold(value, |value, name| json!({ name: value }))
}

#[test]
fn claudes_limits_follow_the_home_and_only_a_stricter_one_stays() {
    for (place, strict, loose) in [
        (
            "permissions.defaultMode",
            json!("plan"),
            json!("acceptEdits"),
        ),
        (
            "permissions.defaultMode",
            json!("dontAsk"),
            json!("bypassPermissions"),
        ),
        (
            "permissions.blockWritesOutsideWorkingDirectories",
            json!(true),
            json!(false),
        ),
        ("permissions.defaultMode", json!("default"), json!("auto")),
        ("sandbox.failIfUnavailable", json!(true), json!(false)),
        ("sandbox.network.strictAllowlist", json!(true), json!(false)),
        (
            "sandbox.network.allowLocalBinding",
            json!(false),
            json!(true),
        ),
        (
            "sandbox.autoAllowBashIfSandboxed",
            json!(false),
            json!(true),
        ),
        (
            "sandbox.allowUnsandboxedCommands",
            json!(false),
            json!(true),
        ),
        ("enableAllProjectMcpServers", json!(false), json!(true)),
        ("skipWebFetchPreflight", json!(false), json!(true)),
        ("useAutoModeDuringPlan", json!(false), json!(true)),
        ("disableRemoteControl", json!(true), json!(false)),
    ] {
        let [none, strict, loose] = [Value::Null, strict, loose].map(|value| at(place, value));
        for (case, last, home, account, wanted) in [
            (
                "tightened in the home",
                Some(&loose),
                &strict,
                &loose,
                &strict,
            ),
            (
                "loosened in the home",
                Some(&strict),
                &loose,
                &strict,
                &loose,
            ),
            (
                "tightened in the account",
                Some(&loose),
                &loose,
                &strict,
                &strict,
            ),
            (
                "loosened in the account",
                Some(&strict),
                &strict,
                &loose,
                &strict,
            ),
            (
                "loosened in the account alone",
                Some(&none),
                &none,
                &loose,
                &none,
            ),
            (
                "tightened in the account alone",
                Some(&none),
                &none,
                &strict,
                &strict,
            ),
            ("removed in the home", Some(&loose), &none, &loose, &none),
            (
                "removed in the account",
                Some(&strict),
                &strict,
                &none,
                &strict,
            ),
            ("nothing known", None, &strict, &loose, &strict),
        ] {
            let merged = claude(last, home, account);
            assert_eq!(merged, *wanted, "{place}: {case}");
        }
    }
}

/// One Dure doesn't know under `permissions` and `sandbox` is one of them, and
/// so is whatever skips a permission prompt.
#[test]
fn what_dure_cannot_rank_of_claude_is_the_homes() {
    for (place, one, other) in [
        ("permissions.later", json!(1), json!(2)),
        (
            "permissions.defaultMode",
            json!("auto"),
            json!("acceptEdits"),
        ),
        ("sandbox.later", json!(1), json!(2)),
        ("sandbox.network.later", json!(1), json!(2)),
        ("autoMode.allow", json!(["a"]), json!(["b"])),
        ("allowedMcpServers", json!([1]), json!([2])),
        ("permissions.defaultMode", json!("delegate"), json!("plan")),
        ("sandbox.enabled", json!(true), json!(false)),
        ("agent", json!("a"), json!("b")),
        ("env.CLAUDE_CODE_DISABLE_ARTIFACT", json!("1"), json!("0")),
        ("env.CLAUDE_CODE_SKIP_LATER", json!("1"), json!("0")),
        ("env.LATER_SANDBOX_MODE", json!("1"), json!("0")),
        (
            "skipDangerousModePermissionPrompt",
            json!(true),
            json!(false),
        ),
        ("skipLaterPermissionPrompt", json!(true), json!(false)),
        ("hooks.Stop", json!([1]), json!([2])),
        ("disableAllHooks", json!(true), json!(false)),
    ] {
        let [none, one, other] = [Value::Null, one, other].map(|value| at(place, value));
        for (home, account) in [(&one, &other), (&other, &one), (&none, &one)] {
            for last in [Some(home), Some(&none), None] {
                assert_eq!(claude(last, home, account), *home, "{place}");
            }
        }
    }
}

/// Rule by rule: what allows something is the home's without what was taken out
/// in the account, what refuses or asks is the home's and what was added there.
#[test]
fn claudes_rules_merge_one_by_one() {
    for (place, adds) in [
        ("permissions.allow", false),
        ("permissions.additionalDirectories", false),
        ("enabledMcpjsonServers", false),
        ("sandbox.excludedCommands", false),
        ("sandbox.network.allowedDomains", false),
        ("sandbox.filesystem.allowWrite", false),
        ("permissions.deny", true),
        ("permissions.ask", true),
        ("disabledMcpjsonServers", true),
        ("deniedMcpServers", true),
        ("sandbox.network.deniedDomains", true),
        ("sandbox.filesystem.denyRead", true),
    ] {
        let list = |entries: &[&str]| at(place, json!(entries));
        let none = json!({});
        let last = list(&["a", "b"]);
        let check = |case: &str, last, home: &Value, account: &Value, wanted: &[&str]| {
            let merged = claude(last, home, account);
            assert_eq!(merged, list(wanted), "{place}: {case}");
        };
        let last = Some(&last);
        check(
            "the same",
            last,
            &list(&["a", "b"]),
            &list(&["a", "b"]),
            &["a", "b"],
        );
        check(
            "changed in the home",
            last,
            &list(&["b", "c"]),
            &list(&["a", "b"]),
            &["b", "c"],
        );
        let both = list(&["a", "b", "new"]);
        check("added in both", last, &both, &both, &["a", "b", "new"]);
        check("emptied in the home", last, &list(&[]), &list(&["a"]), &[]);
        if adds {
            let added = list(&["a", "b", "mine"]);
            check(
                "added",
                last,
                &list(&["b", "c"]),
                &added,
                &["b", "c", "mine"],
            );
            check(
                "taken out",
                last,
                &list(&["a", "b"]),
                &list(&["a"]),
                &["a", "b"],
            );
            check("alone", Some(&none), &none, &list(&["mine"]), &["mine"]);
            check(
                "nothing known",
                None,
                &list(&["a"]),
                &list(&["mine"]),
                &["a", "mine"],
            );
        } else {
            let added = list(&["a", "b", "mine"]);
            check("added", last, &list(&["a", "b"]), &added, &["a", "b"]);
            check(
                "taken out",
                last,
                &list(&["a", "b", "c"]),
                &list(&["a"]),
                &["a", "c"],
            );
            assert_eq!(
                claude(Some(&none), &none, &list(&["mine"])),
                none,
                "{place}"
            );
            check(
                "nothing known",
                None,
                &list(&["a"]),
                &list(&["mine"]),
                &["a"],
            );
        }
    }
}

#[test]
fn a_claude_setting_that_is_no_limit_stays_in_the_account() {
    for (place, one, other) in [
        ("model", json!("a"), json!("b")),
        ("env.TOKEN", json!("a"), json!("b")),
        ("enabledPlugins.a@b", json!(true), json!(false)),
        (
            "statusLine",
            json!({"type": "command", "command": "a"}),
            json!({"type": "command", "command": "b"}),
        ),
        (
            "extraKnownMarketplaces.a",
            json!({"source": {"a": 1}}),
            json!({"source": {"b": 1}}),
        ),
    ] {
        let [none, one, other] = [Value::Null, one, other].map(|value| at(place, value));
        assert_eq!(claude(Some(&one), &one, &other), other, "{place}");
        assert_eq!(claude(Some(&none), &none, &one), one, "{place}");
        assert_eq!(claude(Some(&one), &other, &one), other, "{place}");
        assert_eq!(claude(Some(&one), &one, &none), none, "{place}");
    }
}

/// Switches that are only ever set to one value, or whose strictest is what
/// Claude does without them.
#[test]
fn a_switch_without_a_loose_value_is_a_limit_too() {
    for place in [
        "disableAutoMode",
        "permissions.disableAutoMode",
        "permissions.disableBypassPermissionsMode",
    ] {
        let (none, set) = (json!({}), at(place, json!("disable")));
        assert_eq!(claude(Some(&none), &set, &none), set, "{place} in the home");
        assert_eq!(
            claude(Some(&none), &none, &set),
            set,
            "{place} in the account"
        );
        assert_eq!(claude(Some(&set), &set, &none), set, "{place} taken out");
        assert_eq!(claude(Some(&set), &none, &set), none, "{place} gone");
    }
    let [never, soon] = ["never", "60s"].map(|it| at("askUserQuestionTimeout", json!(it)));
    assert_eq!(claude(Some(&soon), &soon, &never), never);
    assert_eq!(claude(Some(&never), &never, &soon), never);
    assert_eq!(claude(Some(&json!({})), &json!({}), &soon), json!({}));
}

/// Something else in the place of a table of limits would leave them all out.
#[test]
fn a_table_of_limits_is_one() {
    let home = json!({"permissions": {"deny": ["Bash"]}, "sandbox": {"failIfUnavailable": true}});
    for other in [json!(null), json!(false), json!([]), json!("off")] {
        for table in ["permissions", "sandbox"] {
            let mut account = home.clone();
            account[table] = other.clone();
            for last in [Some(&home), None] {
                assert_eq!(claude(last, &home, &account), home, "{table}: {other}");
            }
        }
    }
}

/// What the real Claude Code 2.1.351 said to each of these values beside a rule
/// that refuses a tool: it took the rule, or left out the whole file.
#[test]
fn a_value_claude_refuses_never_becomes_an_accounts_own() {
    let answers: Value = serde_json::from_str(include_str!("claude_shapes_tests.json")).unwrap();
    let none = json!({});
    for (answer, is_accepted) in [("accepted", true), ("refused", false)] {
        for case in answers[answer].as_array().unwrap() {
            let account = json!({ case[0].as_str().unwrap(): case[1] });
            let wanted = if is_accepted { &account } else { &none };
            for last in [Some(&none), None] {
                assert_eq!(claude(last, &none, &account), *wanted, "{answer}: {case}");
            }
            // Nor does a file with it pass for one that can be started on.
            let files = [&none, &account].map(|it| it.to_string().into_bytes());
            let starts = CLAUDE_SETTINGS.has_every_limit::<Value>(&files[0], &files[1], None, &[]);
            assert_eq!(starts, is_accepted, "{answer}: {case}");
            // The same in the home is no change of the account.
            assert!(CLAUDE_SETTINGS.has_every_limit::<Value>(&files[1], &files[1], None, &[]));
        }
    }
}

/// The same for an entry somebody adds to a list that refuses or asks. Claude
/// drops a wrong rule alone, but not a wrong entry of most other lists.
#[test]
fn an_entry_claude_refuses_never_joins_the_homes() {
    let answers: Value = serde_json::from_str(include_str!("claude_shapes_tests.json")).unwrap();
    for (answer, is_taken) in [("entriesTaken", true), ("entriesRefused", false)] {
        for case in answers[answer].as_array().unwrap() {
            let (place, entry) = (case[0].as_str().unwrap(), &case[1]);
            let home = at(place, json!(["mine"]));
            let account = at(place, json!(["mine", entry]));
            let merged = claude(Some(&home), &home, &account);
            // Dure may leave out more than Claude would.
            let wanted = if merged == account {
                is_taken
            } else {
                merged == home
            };
            assert!(wanted, "{answer}: {case}: {merged}");
            let files = [&home, &account].map(|it| it.to_string().into_bytes());
            let starts = CLAUDE_SETTINGS.has_every_limit::<Value>(&files[0], &files[1], None, &[]);
            assert_eq!(starts, merged == account, "{answer}: {case}");
        }
    }
    // Nor is it left out where Claude takes it.
    for (place, entry) in [
        ("permissions.deny", json!("Bash(git push:*)")),
        ("permissions.ask", json!("Edit")),
        ("disabledMcpjsonServers", json!("a")),
        ("deniedMcpServers", json!({"serverName": "a"})),
        ("sandbox.network.deniedDomains", json!("a.b")),
        ("sandbox.filesystem.denyRead", json!("/a")),
        ("sandbox.filesystem.denyWrite", json!("/a")),
        (
            "sandbox.credentials.files",
            json!({"path": "/a", "mode": "deny"}),
        ),
        (
            "sandbox.credentials.envVars",
            json!({"name": "A", "mode": "deny"}),
        ),
    ] {
        let (none, account) = (json!({}), at(place, json!([entry])));
        assert_eq!(claude(Some(&none), &none, &account), account, "{place}");
        let known = answers["entriesTaken"].as_array().unwrap();
        assert!(known.contains(&json!([place, entry])) || place.starts_with("permissions"));
    }
}

/// `mask` hides less than `deny`, so an account doesn't put it beside one.
#[test]
fn a_milder_entry_of_the_account_does_not_join_the_homes() {
    let home = json!({"sandbox": {"credentials": {"files": [{"path": "/a", "mode": "deny"}]}}});
    let mut account = home.clone();
    let files = &mut account["sandbox"]["credentials"]["files"];
    let milder = json!({"path": "/a", "mode": "mask"});
    files.as_array_mut().unwrap().push(milder);
    assert_eq!(claude(Some(&home), &home, &account), home);
}

/// One Dure doesn't know may be one Claude does, with another shape.
#[test]
fn a_claude_setting_dure_does_not_know_is_the_homes() {
    let (none, later) = (json!({}), json!({"later": true, "laterTable": {"a": 1}}));
    assert_eq!(claude(Some(&none), &none, &later), none);
    assert_eq!(claude(Some(&none), &later, &none), later);
}

/// The providers read a file that starts with this mark.
#[test]
fn a_byte_order_mark_is_no_mistake() {
    for (home, account) in [
        ("\u{feff}{\"model\":\"a\"}", "{\"theme\":\"b\"}"),
        ("{\"model\":\"a\"}", "\u{feff}{\"theme\":\"b\"}"),
    ] {
        let (home, account) = (home.as_bytes(), account.as_bytes());
        let last = digests(&json!({}));
        let merged = CLAUDE_SETTINGS.merge_content::<Value>(home, Some(account), Some(&last), &[]);
        let Merged::From(content, _) = merged else {
            panic!("it was read as a mistake");
        };
        let merged: Value = serde_json::from_slice(&content).unwrap();
        assert_eq!(merged, json!({"model": "a", "theme": "b"}));
    }
}
