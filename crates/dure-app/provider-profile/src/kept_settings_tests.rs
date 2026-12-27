use super::*;
#[cfg(unix)]
use crate::prepare_reviewed_overlay as refresh_fixture;
#[cfg(windows)]
use crate::windows_tests::refresh as refresh_fixture;

const TOKEN: &str = "qa-token-value";

/// A provider's home and one account of it, launched as Dure launches them.
struct Account {
    home: tempfile::TempDir,
    provider: &'static str,
}

impl Account {
    fn new(provider: &'static str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let account = Self { home, provider };
        std::fs::create_dir_all(account.shared("")).unwrap();
        std::fs::create_dir_all(account.own("")).unwrap();
        account
    }

    /// A path in the provider's home.
    fn shared(&self, name: &str) -> PathBuf {
        let policy = reviewed_overlay_policy(self.provider).unwrap();
        self.home
            .path()
            .join(policy.canonical_directory_name)
            .join(name)
    }

    /// A path in the account's folder.
    fn own(&self, name: &str) -> PathBuf {
        let folder = format!(".dure/accounts/{}-work", self.provider);
        self.home.path().join(folder).join(name)
    }

    fn launch(&self) {
        self.launch_with(
            FaultInjection::default(),
            Some("/fixture/managed-codex-notify.sh"),
        )
        .unwrap();
    }

    /// A launch by the backend, which names no notify program.
    fn launch_without_notify(&self) {
        self.launch_with(FaultInjection::default(), None).unwrap();
    }

    fn launch_with(
        &self,
        fault: FaultInjection,
        notify: Option<&str>,
    ) -> Result<Option<Unrefreshed>, String> {
        refresh_fixture(
            self.home.path(),
            &self.own(""),
            reviewed_overlay_policy(self.provider)?,
            fault,
            notify,
        )
    }

    /// Every file of the account's folder with its content.
    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        std::fs::read_dir(self.own(""))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| std::fs::symlink_metadata(path).unwrap().is_file())
            .map(|path| (path.clone(), std::fs::read(&path).unwrap()))
            .collect()
    }

    /// The kept copies of `name`, oldest first.
    fn kept(&self, name: &str) -> Vec<PathBuf> {
        let mut copies: Vec<_> = std::fs::read_dir(self.own(""))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                let file = path.file_name().unwrap().to_str().unwrap();
                file.starts_with(&format!("{name}.kept-"))
            })
            .collect();
        copies.sort();
        copies
    }
}

/// Saves `added` to a TOML file as Codex does: what else is there stays.
fn save(path: &Path, added: &str) {
    fn add(table: &mut toml::Table, added: toml::Table) {
        for (name, value) in added {
            match (table.get_mut(&name), value) {
                (Some(toml::Value::Table(table)), toml::Value::Table(added)) => add(table, added),
                (_, value) => drop(table.insert(name, value)),
            }
        }
    }
    let mut document = document(path);
    add(&mut document, toml::from_str(added).unwrap());
    std::fs::write(path, toml::to_string(&document).unwrap()).unwrap();
}

fn document(path: &Path) -> toml::Table {
    let content = std::fs::read_to_string(path).unwrap_or_default();
    toml::from_str(&content).unwrap()
}

fn json(path: &Path) -> serde_json::Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

/// Whether the file at `path` has every setting of `settings`.
fn has(path: &Path, settings: &str) -> bool {
    fn within(settings: &toml::Table, table: &toml::Table) -> bool {
        settings
            .iter()
            .all(|(name, value)| match (value, table.get(name)) {
                (toml::Value::Table(settings), Some(toml::Value::Table(table))) => {
                    within(settings, table)
                }
                (value, found) => found == Some(value),
            })
    }
    within(&toml::from_str(settings).unwrap(), &document(path))
}

/// A setting an account can't have for itself, so a launch takes it out.
const LOOSE: &str = "sandbox_mode = 'danger-full-access'\n";

fn server() -> String {
    format!(
        "\n[mcp_servers.demo]\ncommand = 'true'\n\
         [mcp_servers.demo.env]\nDEMO_TOKEN = '{TOKEN}'\n"
    )
}

const PROJECT: &str = "\n[projects.'/fixture/project']\ntrust_level = 'trusted'\n";
const REFUSED_PROJECT: &str = "\n[projects.'/fixture/other']\ntrust_level = 'untrusted'\n";

#[test]
fn a_setting_added_in_the_account_stays_there_and_one_of_the_homes_goes_with_it() {
    for added in [
        server().as_str(),
        REFUSED_PROJECT,
        "\n[tui]\nanimations = false\n",
    ] {
        let account = Account::new("codex");
        let (shared, own) = (account.shared("config.toml"), account.own("config.toml"));
        std::fs::write(&shared, "model = 'fixture'\n").unwrap();
        account.launch();

        save(&shared, added);
        account.launch();
        assert!(has(&own, added), "it follows the home");

        std::fs::write(&shared, "model = 'fixture'\n").unwrap();
        account.launch();
        assert!(!has(&own, added), "it was the home's");

        save(&own, added);
        save(&shared, "\n[features]\nfixture = true\n");
        let home = std::fs::read(&shared).unwrap();
        for _ in 0..2 {
            account.launch();
            assert!(has(&own, added), "it is the account's own");
            assert!(has(&own, "[features]\nfixture = true\n"));
        }
        assert_eq!(std::fs::read(&shared).unwrap(), home);
        assert!(account.kept("config.toml").is_empty(), "nothing is lost");
    }
}

#[test]
fn a_setting_changed_in_the_account_stays_whatever_the_home_did_with_it() {
    let changes = [
        ("model = 'fixture'", "model = 'own'", "model = 'shared'"),
        ("= 'trusted'", "= 'untrusted'", "= 'ask'"),
        (TOKEN, "own-token-value", "shared-token-value"),
    ];
    let base = format!("model = 'fixture'\n{}{PROJECT}", server());
    for (from, own_value, shared_value) in changes {
        for (own_value, shared_value, wanted) in [
            (own_value, from, own_value),
            (own_value, shared_value, own_value),
            (from, shared_value, shared_value),
            (shared_value, shared_value, shared_value),
        ] {
            let account = Account::new("codex");
            let (shared, own) = (account.shared("config.toml"), account.own("config.toml"));
            std::fs::write(&shared, &base).unwrap();
            // Byte for byte the home's file, so the values can be replaced.
            account.launch_without_notify();
            std::fs::write(&own, base.replace(from, own_value)).unwrap();
            std::fs::write(&shared, base.replace(from, shared_value)).unwrap();
            account.launch();
            assert!(has(&own, &base.replace(from, wanted)), "{wanted}");
            assert!(account.kept("config.toml").is_empty(), "{wanted}");
        }
    }
}

/// A limit on what runs without a question is the home's. What a person set in
/// the account is kept beside it.
#[test]
fn a_looser_limit_of_the_account_goes_and_is_kept() {
    for (home, own) in [
        ("", LOOSE),
        ("sandbox_mode = 'read-only'\n", LOOSE),
        ("", "[permissions.mine]\nfixture = 1\n"),
        (
            "[mcp_servers.demo]\ncommand = 'true'\n",
            "[mcp_servers.demo.tools.write]\napproval_mode = 'approve'\n",
        ),
    ] {
        let account = Account::new("codex");
        let (shared, path) = (account.shared("config.toml"), account.own("config.toml"));
        std::fs::write(&shared, format!("model = 'fixture'\n{home}")).unwrap();
        account.launch();
        save(&path, own);
        let before = std::fs::read(&path).unwrap();
        account.launch();
        assert!(!has(&path, own) && has(&path, home), "{own}");
        let kept = account.kept("config.toml");
        assert_eq!(kept.len(), 1, "{own}");
        assert_eq!(std::fs::read(&kept[0]).unwrap(), before);
    }
}

/// Codex refuses a file with a mistake in it, and Claude leaves out every rule
/// in it. So the accounts wait, and lose nothing by it.
#[test]
fn an_account_waits_for_a_mistake_in_the_homes_file() {
    let token = format!("token = '{TOKEN}'\n");
    for (provider, name, home, own, next) in [
        (
            "codex",
            "config.toml",
            "model = 'home'\n",
            "model = 'home'\nreview_model = 'mine'\n",
            "model = 'next'\n",
        ),
        (
            "claude",
            "settings.json",
            r#"{"model":"home"}"#,
            r#"{"model":"home","language":"mine"}"#,
            r#"{"model":"next"}"#,
        ),
        (
            "claude",
            "settings.local.json",
            r#"{"model":"home"}"#,
            r#"{"model":"home","language":"mine"}"#,
            r#"{"model":"next"}"#,
        ),
    ] {
        let account = Account::new(provider);
        let (shared, path) = (account.shared(name), account.own(name));
        std::fs::write(&shared, home).unwrap();
        account.launch_without_notify();
        std::fs::write(&path, own).unwrap();
        let before = account.files();
        std::fs::write(&shared, format!("{token}[broken")).unwrap();
        let refusal = account
            .launch_with(FaultInjection::default(), None)
            .unwrap_err();
        let reason = format!("credential_overlay_home_unreadable: {name} ");
        assert!(refusal.starts_with(&reason), "{refusal}");
        assert!(!refusal.contains(TOKEN) && !refusal.contains("token"));
        assert_eq!(account.files(), before);

        std::fs::write(&shared, next).unwrap();
        account.launch_without_notify();
        let launched = std::fs::read_to_string(&path).unwrap();
        assert!(
            launched.contains("next") && launched.contains("mine"),
            "{launched}"
        );
        assert!(account.kept(name).is_empty());
    }
}

/// Codex starts without hooks it can't read, so the account gets that file as
/// it did before, and its own is kept.
#[test]
fn a_mistake_in_the_homes_hooks_stops_no_launch() {
    let account = Account::new("codex");
    std::fs::write(account.shared("hooks.json"), r#"{"hooks":{}}"#).unwrap();
    account.launch();
    let own = r#"{"hooks":{"Stop":[1]}}"#;
    std::fs::write(account.own("hooks.json"), own).unwrap();
    std::fs::write(account.shared("hooks.json"), "{broken").unwrap();
    account.launch();
    let kept = account.kept("hooks.json");
    assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), own);
    let fixed = r#"{"hooks":{"Stop":[2]}}"#;
    std::fs::write(account.shared("hooks.json"), fixed).unwrap();
    account.launch();
    let launched = std::fs::read_to_string(account.own("hooks.json")).unwrap();
    assert_eq!(launched, fixed);
}

/// Nobody removed anything in an account whose file is gone.
#[test]
fn an_account_without_a_file_gets_the_homes() {
    for name in ["config.toml", "hooks.json"] {
        let account = Account::new("codex");
        let content =
            ["model = 'fixture'\n", r#"{"hooks":{"Stop":[1]}}"#][(name == "hooks.json") as usize];
        std::fs::write(account.shared(name), content).unwrap();
        account.launch_without_notify();
        for empty in [false, true] {
            std::fs::remove_file(account.own(name)).unwrap();
            if empty {
                std::fs::write(account.own(name), "").unwrap();
            }
            account.launch_without_notify();
            assert_eq!(std::fs::read_to_string(account.own(name)).unwrap(), content);
        }
    }
}

/// The record says what a launch merged, not what the home has by then.
#[test]
fn a_change_in_the_home_during_a_launch_is_followed_by_the_next_one() {
    let account = Account::new("codex");
    let folders = [account.shared(""), account.own("")];
    let shared = account.shared("config.toml");
    std::fs::write(&shared, "model = 'first'\n").unwrap();
    let (transaction, keeper) = write_config(&account, folders.each_ref().map(|it| &**it));
    std::fs::write(&shared, "model = 'second'\n").unwrap();
    transaction.commit().unwrap();
    keeper.finish();

    account.launch();
    assert!(has(&account.own("config.toml"), "model = 'second'\n"));
}

/// A launch that ends between writing the files and the record leaves none, so
/// the home's new value is not taken for a person's change in the account.
#[test]
fn an_account_follows_the_home_after_a_launch_that_was_cut_off() {
    for has_no_file in [false, true] {
        let account = Account::new("codex");
        let folders = [account.shared(""), account.own("")];
        let (shared, own) = (account.shared("config.toml"), account.own("config.toml"));
        std::fs::write(&shared, "model = 'first'\n").unwrap();
        account.launch_without_notify();
        std::fs::write(&shared, "model = 'second'\n").unwrap();
        if has_no_file {
            std::fs::remove_file(&own).unwrap();
        }
        let (transaction, _) = write_config(&account, folders.each_ref().map(|it| &**it));
        std::mem::forget(transaction);
        std::fs::write(&shared, "model = 'third'\n").unwrap();
        account.launch();
        assert!(has(&own, "model = 'third'\n"), "{has_no_file}");
    }
}

/// A plugin, a setting and the instructions, whatever else changes in the home.
#[test]
fn what_was_changed_in_a_claude_account_stays() {
    let account = Account::new("claude");
    let (settings, instructions) = (account.own("settings.json"), account.own("CLAUDE.md"));
    let home = |theme: &str, text: &str| {
        let settings = serde_json::json!({"theme": theme, "permissions": {"allow": ["Read"]}});
        std::fs::write(account.shared("settings.json"), settings.to_string()).unwrap();
        std::fs::write(account.shared("CLAUDE.md"), text).unwrap();
    };
    home("dark", "Be brief.\n");
    account.launch();
    home("light", "Be thorough.\n");
    account.launch();
    assert_eq!(json(&settings)["theme"], "light", "it follows the home");
    assert_eq!(std::fs::read(&instructions).unwrap(), b"Be thorough.\n");

    let mut changed = json(&settings);
    changed["enabledPlugins"] = serde_json::json!({"demo@fixture": true});
    changed["model"] = "mine".into();
    std::fs::write(&settings, changed.to_string()).unwrap();
    std::fs::write(&instructions, "Mine.\n").unwrap();
    home("dark", "Be brief.\n");
    for _ in 0..2 {
        account.launch();
        assert_eq!(
            json(&settings),
            serde_json::json!({
                "theme": "dark",
                "permissions": {"allow": ["Read"]},
                "enabledPlugins": {"demo@fixture": true},
                "model": "mine",
            })
        );
        assert_eq!(std::fs::read(&instructions).unwrap(), b"Mine.\n");
    }
    for name in ["settings.json", "CLAUDE.md"] {
        assert!(account.kept(name).is_empty());
    }

    // A text that can't be lost is never kept either.
    std::fs::write(&instructions, "Be brief.\n").unwrap();
    home("dark", "Be thorough.\n");
    account.launch();
    assert_eq!(std::fs::read(&instructions).unwrap(), b"Be thorough.\n");
}

/// Claude leaves out a whole file over one value it doesn't accept, the home's
/// rules in it too. So such a value is taken out again, and kept.
#[test]
fn a_value_claude_refuses_does_not_stay_in_an_account() {
    let account = Account::new("claude");
    let home = r#"{"permissions":{"deny":["Bash"]}}"#;
    std::fs::write(account.shared("settings.json"), home).unwrap();
    account.launch();
    let own = r#"{"permissions":{"deny":["Bash"]},"model":5,"language":"mine"}"#;
    std::fs::write(account.own("settings.json"), own).unwrap();
    account.launch();
    assert_eq!(
        json(&account.own("settings.json")),
        serde_json::json!({"permissions": {"deny": ["Bash"]}, "language": "mine"})
    );
    let kept = account.kept("settings.json");
    assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), own);
}

/// The instructions are one text, and an emptied one is a choice as well.
#[test]
fn a_claude_accounts_own_instructions_stay_even_when_they_are_empty() {
    let account = Account::new("claude");
    let (shared, own) = (account.shared("CLAUDE.md"), account.own("CLAUDE.md"));
    std::fs::write(&shared, "Be brief.\n").unwrap();
    account.launch();
    std::fs::write(&own, "").unwrap();
    std::fs::write(&shared, "Be thorough.\n").unwrap();
    account.launch();
    assert_eq!(std::fs::read(&own).unwrap(), b"");

    // With nothing known of the last launch the home's counts.
    std::fs::write(&own, "Mine.\n").unwrap();
    std::fs::remove_file(account.own(kept_settings::RECORD_FILE)).unwrap();
    account.launch();
    assert_eq!(std::fs::read(&own).unwrap(), b"Be thorough.\n");
    let kept = account.kept("CLAUDE.md");
    assert_eq!(std::fs::read(&kept[0]).unwrap(), b"Mine.\n");
}

/// Claude takes an empty settings file for one without settings.
#[test]
fn an_empty_settings_file_of_the_home_has_no_settings() {
    let account = Account::new("claude");
    std::fs::write(account.shared("settings.json"), r#"{"a":1}"#).unwrap();
    account.launch();
    let own = r#"{"a":1,"language":"mine"}"#;
    std::fs::write(account.own("settings.json"), own).unwrap();
    std::fs::write(account.shared("settings.json"), "").unwrap();
    account.launch();
    let launched = json(&account.own("settings.json"));
    assert_eq!(launched, serde_json::json!({"language": "mine"}));
}

/// A hook that decides for a person is the home's, and one set in the account
/// is kept. What Codex saves about hooks stays in the account.
#[test]
fn hooks_set_in_the_account_go_and_are_kept() {
    for (name, home, own) in [
        (
            "hooks.json",
            r#"{"hooks":{"Stop":[1]}}"#,
            r#"{"hooks":{"Stop":[1],"PreToolUse":[2]}}"#,
        ),
        (
            "config.toml",
            "[[hooks.Stop]]\nhooks = []\n",
            "[[hooks.Stop]]\nhooks = []\n\n[[hooks.PreToolUse]]\nhooks = []\n",
        ),
    ] {
        let account = Account::new("codex");
        std::fs::write(account.shared(name), home).unwrap();
        account.launch_without_notify();
        std::fs::write(account.own(name), own).unwrap();
        account.launch_without_notify();
        assert_eq!(std::fs::read_to_string(account.own(name)).unwrap(), home);
        let kept = account.kept(name);
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), own, "{name}");
    }

    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    let state = "[hooks.state.'/fixture/hooks.json:stop:0:0']\nenabled = false\n";
    save(&account.own("config.toml"), state);
    account.launch();
    assert!(has(&account.own("config.toml"), state));
    assert!(account.kept("config.toml").is_empty());
}

#[test]
fn ordinary_launches_keep_nothing() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    std::fs::write(account.shared("models_cache.json"), "{\"fetched\":1}").unwrap();
    for launch in 0..4 {
        account.launch();
        // What Codex saves at a launch by itself, and a hook the person trusted,
        // which the next launch carries over.
        save(
            &own,
            &format!(
                "\n[tui]\nscreen_reader_detection_done = true\n\
                 [tui.model_availability_nux]\nfixture = {launch}\n\
                 [notice.external_config_migration_prompts]\nhome_last_prompted_at = {launch}\n"
            ),
        );
        if launch == 0 {
            save(
                &own,
                "\n[hooks.state.'/fixture/hooks.json:stop:0:0']\nenabled = true\n",
            );
        }
        std::fs::write(
            account.own("models_cache.json"),
            format!("{{\"fetched\":{launch}}}"),
        )
        .unwrap();
        // The backend and the app name different notify programs.
        account.launch_without_notify();
    }
    assert!(account.kept("config.toml").is_empty());
    assert!(account.kept("models_cache.json").is_empty());
}

#[test]
fn removing_or_rearranging_settings_in_the_account_keeps_nothing() {
    let account = Account::new("codex");
    std::fs::write(
        account.shared("config.toml"),
        format!("model = 'fixture'\n{}{PROJECT}", server()),
    )
    .unwrap();
    account.launch();
    std::fs::write(
        account.own("config.toml"),
        format!("# mine\nmodel = \"fixture\"\n{PROJECT}"),
    )
    .unwrap();
    account.launch();
    assert!(account.kept("config.toml").is_empty());
}

#[test]
fn the_kept_copy_is_the_replaced_file_itself() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    save(&own, LOOSE);
    #[cfg(unix)]
    std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o640)).unwrap();
    let before = Entry::at(&own).unwrap();

    account.launch();

    let kept = Entry::at(&account.kept("config.toml")[0]).unwrap();
    assert_eq!(kept.id(), before.id());
    let (kept, before) = (kept.metadata(), before.metadata());
    #[cfg(unix)]
    assert_eq!(
        (kept.ino(), kept.uid(), kept.gid(), kept.mode()),
        (before.ino(), before.uid(), before.gid(), before.mode())
    );
    assert_eq!(kept.modified().unwrap(), before.modified().unwrap());
}

#[test]
fn a_loss_is_kept_once_and_only_the_last_few_copies_stay() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    let lose = |own_one: usize| {
        std::fs::write(&own, format!("default_permissions = 'own-{own_one}'\n")).unwrap();
        account.launch();
    };
    for _ in 0..3 {
        lose(0);
    }
    assert_eq!(account.kept("config.toml").len(), 1, "the same loss again");

    // Files a person named alike are not Dure's to remove.
    let mine = account.own("config.toml.kept-mine");
    std::fs::write(&mine, "model = 'mine'\n").unwrap();
    for own_one in 1..8 {
        lose(own_one);
    }
    let kept: Vec<_> = account
        .kept("config.toml")
        .iter()
        .filter(|path| **path != mine)
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    let expected: Vec<_> = (3..8)
        .map(|own_one| format!("default_permissions = 'own-{own_one}'\n"))
        .collect();
    assert_eq!(kept, expected);
    assert!(mine.exists());
}

/// A limit set once, pushed back by other changes, then set and lost again:
/// the copy that has it counts as new.
#[test]
fn a_loss_that_comes_back_is_not_pushed_out_by_older_ones() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    let lose = |added: &str| {
        save(&own, added);
        account.launch();
    };
    let other = |setting: &str| format!("[permissions.{setting}]\nfixture = 1\n");
    lose(LOOSE);
    for setting in ["a", "b", "c", "d"] {
        lose(&other(setting));
    }
    lose(LOOSE);
    for setting in ["e", "f", "g", "h"] {
        lose(&other(setting));
    }
    let kept = account.kept("config.toml");
    assert_eq!(kept.len(), 5);
    assert_eq!(kept.iter().filter(|path| has(path, LOOSE)).count(), 1);
    lose(&other("i"));
    assert!(
        !account
            .kept("config.toml")
            .iter()
            .any(|path| has(path, LOOSE))
    );
}

/// A Chat that skips permissions has Codex trust its repository by itself. In
/// one the home doesn't trust, each launch takes that back, and losing it loses
/// nothing of a person's.
#[test]
fn a_folder_codex_trusts_by_itself_makes_no_copy_where_the_home_does_not() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), REFUSED_PROJECT).unwrap();
    account.launch();
    save(&own, &REFUSED_PROJECT.replace("untrusted", "trusted"));
    account.launch();
    assert!(has(&own, REFUSED_PROJECT));
    assert!(account.kept("config.toml").is_empty());
}

/// With and without a record, and with the person's own program behind it.
#[test]
fn dures_own_notify_program_is_never_a_loss() {
    for home_has_a_config in [false, true] {
        let account = Account::new("codex");
        let notify = "notify = ['/earlier/managed-codex-notify.sh', '/mine']\n";
        std::fs::write(account.own("config.toml"), notify).unwrap();
        if home_has_a_config {
            std::fs::write(account.shared("config.toml"), "notify = ['/mine']\n").unwrap();
        }
        account.launch();
        account.launch_without_notify();
        account.launch();
        assert!(account.kept("config.toml").is_empty());
    }
}

#[test]
fn the_first_launch_without_a_record_keeps_what_it_cannot_tell_apart() {
    for (own, copies) in [("model = 'fixture'\n", 0), ("model = 'earlier'\n", 1)] {
        let account = Account::new("codex");
        std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
        std::fs::write(account.own("config.toml"), own).unwrap();
        account.launch();
        assert_eq!(account.kept("config.toml").len(), copies, "{own}");
        std::fs::write(account.shared("config.toml"), "model = 'next'\n").unwrap();
        account.launch();
        assert_eq!(account.kept("config.toml").len(), copies, "{own}");
    }
}

#[test]
fn settings_saved_while_the_home_has_no_file_are_the_accounts_own() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(&own, "model = 'own'\n").unwrap();
    account.launch();
    account.launch();
    let home = "model = 'home'\n[tui]\nanimations = false\n";
    std::fs::write(account.shared("config.toml"), home).unwrap();
    account.launch();
    let merged = "model = 'own'\n[tui]\nanimations = false\n";
    assert!(has(&own, merged) && account.kept("config.toml").is_empty());

    let account = Account::new("claude");
    let own = account.own("settings.json");
    std::fs::write(&own, r#"{"model":"own"}"#).unwrap();
    account.launch();
    account.launch();
    let home = r#"{"model":"home","language":"home"}"#;
    std::fs::write(account.shared("settings.json"), home).unwrap();
    account.launch();
    let merged = serde_json::json!({"model": "own", "language": "home"});
    assert_eq!(json(&own), merged);
    assert!(account.kept("settings.json").is_empty());
}

/// The account keeps the last values while the home has no file. They are
/// still the home's, so their going later is no loss.
#[test]
fn settings_from_the_home_stay_its_own_while_it_has_no_file() {
    let account = Account::new("codex");
    let shared = account.shared("config.toml");
    std::fs::write(&shared, "model = 'fixture'\n").unwrap();
    account.launch();
    std::fs::remove_file(&shared).unwrap();
    account.launch();
    account.launch();
    std::fs::write(&shared, "model = 'next'\n").unwrap();
    account.launch();
    assert!(account.kept("config.toml").is_empty());
}

#[test]
fn every_settings_file_of_both_providers_is_kept() {
    for (provider, name, shared, own) in [
        (
            "codex",
            "hooks.json",
            r#"{"hooks":{}}"#,
            r#"{"hooks":{"Stop":[1]}}"#,
        ),
        (
            "claude",
            "settings.json",
            r#"{"theme":"dark"}"#,
            r#"{"theme":"dark","hooks":{"Stop":[1]}}"#,
        ),
        (
            "claude",
            "settings.local.json",
            r#"{"permissions":{"allow":["Read"]}}"#,
            r#"{"permissions":{"allow":["Read","Edit"]}}"#,
        ),
    ] {
        let account = Account::new(provider);
        std::fs::write(account.shared(name), shared).unwrap();
        account.launch();
        std::fs::write(account.own(name), own).unwrap();
        account.launch();
        let kept = account.kept(name);
        assert_eq!(kept.len(), 1, "{name}");
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), own);
        assert_eq!(std::fs::read_to_string(account.own(name)).unwrap(), shared);
    }
}

#[test]
fn every_settings_file_is_one_a_launch_writes() {
    for provider in ["codex", "claude"] {
        let policy = reviewed_overlay_policy(provider).unwrap();
        for file in policy.settings_files {
            assert!(policy.spawn_sync_files.contains(&file.name));
        }
    }
}

#[test]
fn a_file_that_does_not_parse_is_kept_whole() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    let broken = format!("{}\nmodel = [broken", server());
    std::fs::write(account.own("config.toml"), &broken).unwrap();
    account.launch();
    let kept = account.kept("config.toml");
    assert_eq!(kept.len(), 1);
    assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), broken);
}

#[cfg(unix)]
#[test]
fn a_file_dure_cannot_read_is_kept_and_does_not_stop_the_launch() {
    for (provider, name) in [("claude", "settings.json"), ("codex", "hooks.json")] {
        let account = Account::new(provider);
        let own = account.own(name);
        std::fs::write(account.shared(name), r#"{"a":1}"#).unwrap();
        account.launch();
        std::fs::write(&own, r#"{"a":2}"#).unwrap();
        std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o000)).unwrap();
        for home in [r#"{"a":3}"#, r#"{"a":4}"#] {
            std::fs::write(account.shared(name), home).unwrap();
            account.launch();
            assert_eq!(account.kept(name).len(), 1, "{name}");
            assert_eq!(std::fs::read_to_string(&own).unwrap(), home, "{name}");
        }
    }
}

/// Writes the account's `config.toml` as a launch does, up to the point where
/// another session of the account can save to it. The folders are the home's
/// and the account's.
fn write_config<'a>(
    account: &Account,
    [shared, folder]: [&'a Path; 2],
) -> (OverlayTransaction, SettingsKeeper<'a>) {
    let mut transaction = OverlayTransaction::default();
    let files = kept_settings::CODEX_FILES;
    let mut keeper = SettingsKeeper::open(files, folder, shared, DiskFault::default());
    let replaced = sync_codex_overlay_config(
        account.home.path(),
        folder,
        None,
        None,
        &mut transaction,
        &mut keeper,
        &mut FaultInjection::default(),
    );
    assert!(replaced.unwrap());
    (transaction, keeper)
}

/// The record must not take a setting another session saves right after the
/// write for the home's.
#[test]
fn a_setting_another_session_saves_during_a_launch_stays_the_accounts_own() {
    let account = Account::new("codex");
    let folders = [account.shared(""), account.own("")];
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    let (transaction, keeper) = write_config(&account, folders.each_ref().map(|it| &**it));
    save(&account.own("config.toml"), &server());
    transaction.commit().unwrap();
    keeper.finish();

    account.launch();
    assert!(has(&account.own("config.toml"), &server()));
}

/// The copy has its own name before the file is replaced, so neither a crash
/// nor another session's save can leave the person without it.
#[test]
fn the_copy_is_there_before_the_file_is_replaced_and_stays_when_it_cannot_go_back() {
    for saved_by_another in [false, true] {
        let account = Account::new("codex");
        let folders = [account.shared(""), account.own("")];
        let own = account.own("config.toml");
        std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
        account.launch_without_notify();
        save(&own, LOOSE);
        let before = std::fs::read(&own).unwrap();
        let (transaction, keeper) = write_config(&account, folders.each_ref().map(|it| &**it));
        if saved_by_another {
            save(&own, "\n[tui]\nanimations = false\n");
            drop(transaction);
            keeper.undo();
        } else {
            // The process ends here.
            std::mem::forget(transaction);
        }
        let kept = account.kept("config.toml");
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read(&kept[0]).unwrap(), before);
    }
}

#[test]
fn a_launch_that_fails_leaves_the_account_as_it_was() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    save(&own, &server());
    save(&own, LOOSE);
    let before = account.files();
    let refusal = account
        .launch_with(FaultInjection::after(Some(1)), None)
        .unwrap_err();
    assert!(!refusal.contains(TOKEN) && !refusal.contains("kept"));
    assert_eq!(account.files(), before);
    account.launch();
    assert_eq!(account.kept("config.toml").len(), 1);
}

#[test]
fn the_record_names_no_setting_and_holds_no_value() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), server()).unwrap();
    account.launch();
    let path = account.own(kept_settings::RECORD_FILE);
    let record = std::fs::read_to_string(&path).unwrap();
    for secret in [TOKEN, "DEMO_TOKEN", "demo", "mcp_servers"] {
        assert!(!record.contains(secret));
    }
    let metadata = Entry::at(&path).unwrap();
    assert!(metadata.owner_only());
    #[cfg(unix)]
    assert_eq!(metadata.metadata().mode() & 0o7777, 0o600);
    account.launch();
    assert_eq!(
        FileGeneration::of(&Entry::at(&path).unwrap()),
        FileGeneration::of(&metadata),
        "an unchanged record is not written again"
    );
}

/// A list is as many settings as it has entries.
#[test]
fn an_entry_added_to_a_list_is_a_loss_and_another_order_is_none() {
    for (own, copies) in [(r#"["Edit","Read"]"#, 0), (r#"["Read","Edit","Bash"]"#, 1)] {
        let account = Account::new("claude");
        let settings = |allow: &str| format!(r#"{{"permissions":{{"allow":{allow}}}}}"#);
        let home = settings(r#"["Read","Edit"]"#);
        std::fs::write(account.shared("settings.json"), &home).unwrap();
        account.launch();
        std::fs::write(account.own("settings.json"), settings(own)).unwrap();
        account.launch();
        assert_eq!(account.kept("settings.json").len(), copies, "{own}");
        let launched = std::fs::read_to_string(account.own("settings.json")).unwrap();
        assert_eq!(launched, home);
    }
}

#[test]
fn an_earlier_builds_record_goes() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    let earlier = account.own(".dure-written-settings-v1");
    std::fs::write(&earlier, "{}").unwrap();
    account.launch();
    assert!(!earlier.exists());
}

#[test]
fn a_damaged_record_keeps_more_and_never_stops_a_launch() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    std::fs::write(account.own(kept_settings::RECORD_FILE), "not a record").unwrap();
    std::fs::write(account.shared("config.toml"), "model = 'next'\n").unwrap();
    account.launch();
    assert_eq!(account.kept("config.toml").len(), 1);
}

/// The person's files stay as they were, byte for byte, and the launch goes on
/// where the account allows nothing it shouldn't.
#[test]
fn a_launch_starts_with_the_accounts_files_when_they_cannot_be_written_or_kept() {
    let writing = [WriteStep::Stage, WriteStep::Backup, WriteStep::Publish];
    let keeping = [WriteStep::Keep];
    // What the home has first and then, and what somebody changed in the
    // account: for Codex something that can't stay and is no limit.
    for (provider, name, first, next, own, steps, copies) in [
        (
            "codex",
            "config.toml",
            "model = 'home'\n",
            "model = 'home'\n",
            Some("model = 'home'\nnotify = ['/mine']\n"),
            [&writing[..], &keeping].concat(),
            1,
        ),
        (
            "claude",
            "settings.json",
            r#"{"model":"a"}"#,
            r#"{"model":"b"}"#,
            None,
            writing.to_vec(),
            0,
        ),
    ] {
        for step in steps {
            let account = Account::new(provider);
            // Written before the settings, so they have to be put back too.
            std::fs::write(account.shared(".personality_migration"), "v1").unwrap();
            std::fs::write(account.shared("CLAUDE.md"), "Be brief.\n").unwrap();
            std::fs::write(account.shared(name), first).unwrap();
            account.launch();
            if let Some(own) = own {
                std::fs::write(account.own(name), own).unwrap();
            }
            std::fs::write(account.shared(".personality_migration"), "v2").unwrap();
            std::fs::write(account.shared("CLAUDE.md"), "Be thorough.\n").unwrap();
            std::fs::write(account.shared(name), next).unwrap();
            let before = account.files();

            let refused = FaultInjection {
                disk: DiskFault(Some(step)),
                ..FaultInjection::default()
            };
            let code = Some(libc::ENOSPC);
            assert_eq!(
                account.launch_with(refused, None).unwrap(),
                Some(Unrefreshed { step, code })
            );
            assert_eq!(account.files(), before, "{provider} {step:?}");

            // Once there is room, the files are written and the old one kept.
            account.launch_without_notify();
            let written = std::fs::read_to_string(account.own(name)).unwrap();
            assert_eq!(written, next);
            assert_eq!(account.kept(name).len(), copies, "{provider} {step:?}");
        }
    }
}

/// An account that allows something the home doesn't, and can't be given the
/// home's limit, doesn't start.
#[cfg(unix)]
#[test]
fn an_account_that_cannot_get_a_limit_of_the_home_does_not_start() {
    const TRUSTED: &str = "[projects.'/fixture']\ntrust_level = 'trusted'\n";
    let codex =
        |model: &str, mode: &str| format!("model = '{model}'\nsandbox_mode = '{mode}'\n{TRUSTED}");
    let first = codex("home", "workspace-write");
    let claude = |permissions: &str| format!(r#"{{"permissions":{permissions}}}"#);
    let read = claude(r#"{"allow":["Read"]}"#);
    type Change = fn(&Path);
    let nothing: Change = |_| {};
    let remove: Change = |record| std::fs::remove_file(record).unwrap();
    let damage: Change = |record| std::fs::write(record, "{}").unwrap();
    // What the home has then, what somebody changed in the account, what
    // happened to the record, and whether the account starts.
    for (provider, name, shared, cases) in [
        (
            "codex",
            "config.toml",
            first.clone(),
            vec![
                (codex("home", "read-only"), None, nothing, false),
                (codex("home", "danger-full-access"), None, nothing, true),
                // It takes a folder's trust back.
                (first.replace(TRUSTED, ""), None, nothing, false),
                (format!("{first}{REFUSED_PROJECT}"), None, nothing, false),
                (codex("next", "workspace-write"), None, nothing, true),
                (first.clone(), None, remove, true),
                (first.clone(), None, damage, true),
                (codex("home", "read-only"), None, damage, false),
                // With an unchanged home, a limit loosened in the account.
                (first.clone(), Some(LOOSE), nothing, false),
                (
                    first.clone(),
                    Some("sandbox_mode = 'read-only'\n"),
                    nothing,
                    true,
                ),
                (
                    first.clone(),
                    Some("approval_policy = 'never'\n"),
                    nothing,
                    false,
                ),
                // Nobody can say whether that allows more than an unset one.
                (
                    format!("approval_policy = 'never'\n{first}"),
                    None,
                    nothing,
                    false,
                ),
            ],
        ),
        (
            "claude",
            "settings.json",
            read.clone(),
            vec![
                (
                    claude(r#"{"allow":["Read"],"deny":["Bash"]}"#),
                    None,
                    nothing,
                    false,
                ),
                (claude("{}"), None, nothing, false),
                (claude(r#"{"allow":["Read","Edit"]}"#), None, nothing, true),
                (
                    r#"{"permissions":{"allow":["Read"]},"a":1}"#.into(),
                    None,
                    nothing,
                    true,
                ),
                (read.clone(), None, remove, true),
                (read.clone(), None, damage, true),
                (
                    claude(r#"{"allow":["Read"],"disableBypassPermissionsMode":"disable"}"#),
                    None,
                    nothing,
                    false,
                ),
                // With an unchanged home, a limit loosened in the account.
                (read.clone(), Some(r#"{"permissions":[]}"#), nothing, false),
                // Claude leaves out every rule of such a file.
                (
                    read.clone(),
                    Some(r#"{"permissions":{"allow":["Read"]},"model":5}"#),
                    nothing,
                    false,
                ),
                (
                    read.clone(),
                    Some(r#"{"permissions":{"allow":["Read","Bash"]}}"#),
                    nothing,
                    false,
                ),
                (
                    read.clone(),
                    Some(r#"{"permissions":{"allow":["Read"],"defaultMode":"bypassPermissions"}}"#),
                    nothing,
                    false,
                ),
                (
                    read,
                    Some(r#"{"permissions":{"allow":["Read"],"deny":["Bash"]}}"#),
                    nothing,
                    true,
                ),
            ],
        ),
    ] {
        for (home, own, change_record, starts) in cases {
            let account = Account::new(provider);
            let (record, path) = (account.own(kept_settings::RECORD_FILE), account.own(name));
            std::fs::write(account.shared(name), &shared).unwrap();
            account.launch();
            change_record(&record);
            std::fs::write(account.shared(name), &home).unwrap();
            match own {
                Some(own) if provider == "codex" => save(&path, own),
                Some(own) => std::fs::write(&path, own).unwrap(),
                None => {}
            }
            // Something to write, whatever the home has.
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
            let files = || {
                let mut files = account.files();
                files.remove(&record);
                files
            };
            let before = files();
            let fault = FaultInjection {
                disk: DiskFault(Some(WriteStep::Stage)),
                ..FaultInjection::default()
            };
            match account.launch_with(fault, None) {
                Ok(unrefreshed) => {
                    assert!(starts && unrefreshed.is_some(), "{home} {own:?}");
                }
                Err(refusal) => assert!(
                    !starts
                        && refusal
                            .starts_with("credential_overlay_unwritable: write the new file: ")
                        && refusal.contains("may have changed"),
                    "{home} {own:?}: {refusal}"
                ),
            }
            assert_eq!(files(), before, "{home} {own:?}");

            // Once there is room it starts, with the home's limits.
            account.launch_without_notify();
            let launched = std::fs::read_to_string(&path).unwrap();
            match own {
                Some(own) if starts && provider == "claude" => assert_eq!(launched, own),
                Some(own) if starts => assert!(has(&path, own)),
                _ if provider == "codex" => assert!(has(&path, &home)),
                _ => assert_eq!(launched, home),
            }
        }
    }
}

/// What Dure can't read can allow anything, so an account with such a file waits
/// until it can be replaced.
#[cfg(unix)]
#[test]
fn an_account_with_a_file_dure_cannot_read_does_not_start_on_it() {
    for (provider, name) in [("claude", "settings.json"), ("codex", "hooks.json")] {
        let account = Account::new(provider);
        std::fs::write(account.shared(name), r#"{"a":1}"#).unwrap();
        account.launch();
        let nothing = std::fs::Permissions::from_mode(0o000);
        std::fs::set_permissions(account.own(name), nothing).unwrap();
        let fault = FaultInjection {
            disk: DiskFault(Some(WriteStep::Stage)),
            ..FaultInjection::default()
        };
        assert!(account.launch_with(fault, None).is_err(), "{name}");
        account.launch();
        let launched = std::fs::read_to_string(account.own(name)).unwrap();
        assert_eq!(launched, r#"{"a":1}"#);
    }
}

/// The record goes with a file that is replaced without being merged, too.
#[test]
fn a_replaced_file_leaves_no_record_of_another_home() {
    let account = Account::new("claude");
    let (shared, own) = (account.shared(""), account.own(""));
    std::fs::write(account.shared("settings.json"), r#"{"a":1}"#).unwrap();
    account.launch();
    let files = kept_settings::CLAUDE_FILES;
    let mut keeper = SettingsKeeper::open(files, &own, &shared, DiskFault::default());
    let next = account.home.path().join("next");
    std::fs::write(&next, r#"{"a":2}"#).unwrap();
    for (home, stays) in [(r#"{"a":1}"#, true), (r#"{"a":2}"#, false)] {
        keeper
            .merge("settings.json", home.as_bytes(), None)
            .unwrap();
        let replaced = account.own("settings.json");
        keeper
            .before_replacing("settings.json", &replaced, &next)
            .map_err(String::from)
            .unwrap();
        assert_eq!(account.own(kept_settings::RECORD_FILE).exists(), stays);
    }
}

/// Without room for the files there is none to save the record again, so it is
/// not touched before they are written.
#[test]
fn a_launch_without_room_leaves_the_record_where_it_is() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'home'\n").unwrap();
    account.launch();
    std::fs::write(account.shared("config.toml"), "model = 'next'\n").unwrap();
    let record = || Entry::at(&account.own(kept_settings::RECORD_FILE)).unwrap();
    let before = FileGeneration::of(&record());
    let fault = FaultInjection {
        disk: DiskFault(Some(WriteStep::Stage)),
        ..FaultInjection::default()
    };
    assert!(account.launch_with(fault, None).unwrap().is_some());
    assert_eq!(FileGeneration::of(&record()), before);
}

/// A refused launch takes nothing from what Dure knows: once the home is as it
/// was, the account starts with its files again.
#[test]
fn an_account_starts_again_once_the_home_is_as_it_was() {
    let account = Account::new("codex");
    let shared = account.shared("config.toml");
    std::fs::write(&shared, "model = 'home'\n").unwrap();
    account.launch();
    save(&account.own("config.toml"), &server());
    let launch = || {
        let fault = FaultInjection {
            disk: DiskFault(Some(WriteStep::Publish)),
            ..FaultInjection::default()
        };
        account.launch_with(fault, None)
    };
    std::fs::write(&shared, "model = 'home'\nsandbox_mode = 'read-only'\n").unwrap();
    assert!(launch().is_err());
    std::fs::write(&shared, "model = 'home'\n").unwrap();
    assert!(launch().unwrap().is_some());
}

/// The record must not take a home that changed during a launch for what was
/// written.
#[test]
fn a_home_that_changes_during_a_launch_is_not_the_one_written() {
    let account = Account::new("codex");
    let folders = [account.shared(""), account.own("")];
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    let (transaction, keeper) = write_config(&account, folders.each_ref().map(|it| &**it));
    std::fs::write(
        account.shared("config.toml"),
        "sandbox_mode = 'read-only'\n",
    )
    .unwrap();
    transaction.commit().unwrap();
    keeper.finish();

    let fault = FaultInjection {
        disk: DiskFault(Some(WriteStep::Stage)),
        ..FaultInjection::default()
    };
    assert!(account.launch_with(fault, None).is_err());
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_written_refuses_the_refresh_and_changes_nothing() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'home'\n").unwrap();
    account.launch();
    save(&account.own("config.toml"), "notify = ['/mine']\n");
    let before = account.files();
    let folder = account.own("");
    // A launch opens the folder's own mode again, so only its refresh runs here.
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
    let refused = refresh_spawn_files(
        account.home.path(),
        &account.shared(""),
        &folder,
        reviewed_overlay_policy("codex").unwrap(),
        None,
        &mut FaultInjection::default(),
    );
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(
        refused.unwrap_err(),
        WriteFailure::Disk { step: WriteStep::Stage, error } if error.raw_os_error() == Some(libc::EACCES)
    ));
    assert_eq!(account.files(), before);
}

/// Without one of the home's settings files the account would start without
/// the person's own rules.
#[test]
fn an_account_that_lacks_a_settings_file_of_the_home_does_not_start_without_it() {
    let account = Account::new("claude");
    std::fs::write(account.shared("settings.json"), r#"{"a":1}"#).unwrap();
    account.launch();
    std::fs::remove_file(account.own("settings.json")).unwrap();
    let fault = FaultInjection {
        disk: DiskFault(Some(WriteStep::Stage)),
        ..FaultInjection::default()
    };
    let refusal = account.launch_with(fault, None).unwrap_err();
    assert!(
        refusal.starts_with("credential_overlay_unwritable: write the new file: "),
        "{refusal}"
    );
}

/// A link or a folder in a file's place is refused today, and a full disk must
/// not let it through: the write fails before the file is looked at.
#[cfg(unix)]
#[test]
fn a_file_dure_would_not_trust_refuses_the_launch_on_a_full_disk_too() {
    for step in [None, Some(WriteStep::Stage)] {
        for provider in ["codex", "claude"] {
            let policy = reviewed_overlay_policy(provider).unwrap();
            for file in policy.settings_files {
                let account = Account::new(provider);
                for name in policy.spawn_sync_files {
                    std::fs::write(account.shared(name), "{}").unwrap();
                }
                account.launch();
                let own = account.own(file.name);
                std::fs::rename(&own, account.own("elsewhere")).unwrap();
                std::os::unix::fs::symlink(account.own("elsewhere"), &own).unwrap();
                let fault = FaultInjection {
                    disk: DiskFault(step),
                    ..FaultInjection::default()
                };
                let refused = account.launch_with(fault, None);
                assert!(refused.is_err(), "{provider} {} {step:?}", file.name);
            }
        }
    }
}

#[test]
fn dure_says_once_that_an_account_started_with_its_old_files() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'home'\n").unwrap();
    let own = account.own("config.toml");
    // Something that can't stay, so there is something to write.
    let change = |name: &str| save(&own, &format!("notify = ['/{name}']\n"));
    let refused = || {
        let fault = FaultInjection {
            disk: DiskFault(Some(WriteStep::Publish)),
            ..FaultInjection::default()
        };
        account.launch_with(fault, None).unwrap()
    };
    account.launch();
    change("first");
    assert!(refused().is_some());
    assert!(refused().is_none());
    account.launch();
    change("second");
    assert!(refused().is_some());
}

/// The next launch then keeps more, instead of trusting an old record.
#[cfg(unix)]
#[test]
fn a_record_that_cannot_be_saved_is_removed_and_stops_nothing() {
    let account = Account::new("claude");
    account.launch();
    let record = account.own(kept_settings::RECORD_FILE);
    let elsewhere = account.own("elsewhere");
    std::fs::rename(&record, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &record).unwrap();
    // Nothing has to be written but the record.
    account.launch();
    assert!(std::fs::symlink_metadata(&record).is_err());
    assert!(elsewhere.exists());
}

#[test]
fn launches_at_the_same_time_keep_one_copy() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    save(&account.own("config.toml"), LOOSE);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| account.launch());
        }
    });
    assert_eq!(account.kept("config.toml").len(), 1);
}

/// Codex ties a decision about a hook to a position. The home's count in an
/// account until a person decides there. When the home gets one more hook, the
/// account's own moves on and Codex asks about it again: no approval is taken
/// for another hook, and none stands in the way of the home's.
#[test]
fn a_decision_stays_with_its_hook_or_goes() {
    for name in ["hooks.json", "config.toml"] {
        let account = Account::new("codex");
        let edit = |file: &Path, change: &dyn Fn(&mut toml::Table)| {
            let text = std::fs::read_to_string(file).unwrap_or_default();
            let mut document: toml::Table = toml::from_str(&text).unwrap();
            let hooks = document.entry("hooks");
            let hooks = hooks.or_insert_with(|| toml::Table::new().into());
            change(hooks.as_table_mut().unwrap());
            std::fs::write(file, toml::to_string(&document).unwrap()).unwrap();
        };
        let has_hooks = |folder: &Path, commands: &[&str]| {
            let groups = commands.iter().map(
                |command| serde_json::json!({"hooks": [{"type": "command", "command": command}]}),
            );
            let groups: serde_json::Value = groups.collect();
            if name == "hooks.json" {
                let hooks = serde_json::json!({"hooks": {"Stop": groups}});
                std::fs::write(folder.join(name), hooks.to_string()).unwrap();
            } else {
                let groups = toml::Value::try_from(&groups).unwrap();
                edit(&folder.join(name), &|hooks| {
                    hooks.insert("Stop".into(), groups.clone());
                });
            }
        };
        let prefix = |folder: &Path| {
            let folder = std::fs::canonicalize(folder).unwrap();
            format!("{}:stop:", folder.join(name).display())
        };
        let decide = |folder: &Path, at: usize, hash: &str| {
            edit(&folder.join("config.toml"), &|hooks| {
                let state = hooks.entry("state");
                let state = state.or_insert_with(|| toml::Table::new().into());
                let decision = toml::Table::from_iter([("trusted_hash".into(), hash.into())]);
                let key = format!("{}{at}:0", prefix(folder));
                let state = state.as_table_mut().unwrap();
                state.insert(key, decision.into());
            });
        };
        let (home, own) = (account.shared(""), account.own(""));
        let launched = |expected: [&str; 2]| {
            account.launch();
            let text = std::fs::read_to_string(own.join("config.toml")).unwrap();
            let document: toml::Table = toml::from_str(&text).unwrap();
            let state = document["hooks"]["state"].as_table().unwrap();
            let found = [0, 1].map(|at| {
                let decision = state.get(&format!("{}{at}:0", prefix(&own)));
                decision.map_or("", |it| it["trusted_hash"].as_str().unwrap())
            });
            assert_eq!(found, expected, "{name}");
        };

        has_hooks(&home, &["home"]);
        decide(&home, 0, "home");
        launched(["home", ""]);
        has_hooks(&own, &["home", "own"]);
        decide(&own, 1, "own");
        launched(["home", "own"]);

        has_hooks(&home, &["edited"]);
        decide(&home, 0, "edited");
        launched(["edited", "own"]);

        decide(&own, 0, "in the account");
        launched(["in the account", "own"]);
        has_hooks(&home, &["again"]);
        decide(&home, 0, "again");
        launched(["in the account", "own"]);

        has_hooks(&home, &["again", "more"]);
        launched(["in the account", ""]);
        decide(&home, 1, "more");
        launched(["in the account", "more"]);
        let text = std::fs::read_to_string(own.join(name)).unwrap();
        let position = |command| text.find(&format!("\"{command}\"")).unwrap();
        assert!(position("again") < position("more") && position("more") < position("own"));
        // Codex asks again, so an approval that went is no loss of a person's.
        assert!(account.kept("config.toml").is_empty(), "{name}");
    }
}
