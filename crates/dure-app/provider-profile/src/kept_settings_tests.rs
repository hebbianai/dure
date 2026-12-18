use super::*;
use std::collections::BTreeSet;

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

    fn launch(&self) -> Vec<String> {
        self.launch_with(None, Some("/fixture/managed-codex-notify.sh"))
            .unwrap()
    }

    fn launch_with(
        &self,
        fail_after: Option<usize>,
        notify: Option<&str>,
    ) -> Result<Vec<String>, String> {
        prepare_reviewed_overlay(
            self.home.path(),
            &self.own(""),
            reviewed_overlay_policy(self.provider)?,
            fail_after,
            notify,
        )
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

/// Saves `added` to a TOML file as Codex does: what is there stays in place.
fn save(path: &Path, added: &str) {
    let mut content = std::fs::read_to_string(path).unwrap_or_default();
    content.push_str(added);
    std::fs::write(path, content).unwrap();
}

fn server() -> String {
    format!(
        "\n[mcp_servers.demo]\ncommand = 'true'\n\
         [mcp_servers.demo.env]\nDEMO_TOKEN = '{TOKEN}'\n"
    )
}

const PROJECT: &str = "\n[projects.'/fixture/project']\ntrust_level = 'trusted'\n";

#[test]
fn a_setting_added_in_the_account_is_kept_and_one_added_in_the_home_is_not() {
    for added in [server().as_str(), PROJECT, "\n[tui]\nanimations = false\n"] {
        let account = Account::new("codex");
        let (shared, own) = (account.shared("config.toml"), account.own("config.toml"));
        std::fs::write(&shared, "model = 'fixture'\n").unwrap();
        account.launch();

        save(&shared, added);
        account.launch();
        assert!(account.kept("config.toml").is_empty(), "the account has it");

        std::fs::write(&shared, "model = 'fixture'\n").unwrap();
        account.launch();
        assert!(account.kept("config.toml").is_empty(), "it was the home's");

        save(&own, added);
        let before = std::fs::read(&own).unwrap();
        save(&shared, "\n[features]\nfixture = true\n");
        account.launch();
        let kept = account.kept("config.toml");
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read(&kept[0]).unwrap(), before);
    }
}

#[test]
fn a_setting_changed_in_the_account_is_kept_whatever_the_home_did_with_it() {
    let changes = [
        ("model = 'fixture'", "model = 'own'", "model = 'shared'"),
        ("= 'trusted'", "= 'untrusted'", "= 'ask'"),
        (TOKEN, "own-token-value", "shared-token-value"),
    ];
    let base = format!("model = 'fixture'\n{}{PROJECT}", server());
    for (from, own_value, shared_value) in changes {
        for home_changed_too in [false, true] {
            let account = Account::new("codex");
            let (shared, own) = (account.shared("config.toml"), account.own("config.toml"));
            std::fs::write(&shared, &base).unwrap();
            // Byte for byte the home's file, so the values can be replaced.
            account.launch_with(None, None).unwrap();
            std::fs::write(&own, base.replace(from, own_value)).unwrap();
            if home_changed_too {
                std::fs::write(&shared, base.replace(from, shared_value)).unwrap();
            }
            account.launch();
            let kept = account.kept("config.toml");
            assert_eq!(kept.len(), 1, "{own_value}");
            assert_eq!(
                std::fs::read_to_string(&kept[0]).unwrap(),
                base.replace(from, own_value)
            );
        }
        // Changed in the home only, or to the same value in both.
        for own_value in [from, shared_value] {
            let account = Account::new("codex");
            std::fs::write(account.shared("config.toml"), &base).unwrap();
            account.launch_with(None, None).unwrap();
            std::fs::write(account.own("config.toml"), base.replace(from, own_value)).unwrap();
            std::fs::write(
                account.shared("config.toml"),
                base.replace(from, shared_value),
            )
            .unwrap();
            account.launch();
            assert!(account.kept("config.toml").is_empty(), "{own_value}");
        }
    }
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
        account.launch_with(None, None).unwrap();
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
    save(&own, &server());
    std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o640)).unwrap();
    let before = std::fs::metadata(&own).unwrap();

    let published = account.launch();

    let kept = std::fs::metadata(&account.kept("config.toml")[0]).unwrap();
    assert_eq!(
        (kept.ino(), kept.uid(), kept.gid(), kept.mode()),
        (before.ino(), before.uid(), before.gid(), before.mode())
    );
    assert_eq!(kept.modified().unwrap(), before.modified().unwrap());
    // The names a launch reports never include the copy's.
    assert_eq!(published, ["config.toml"]);
}

#[test]
fn a_loss_is_kept_once_and_only_the_last_few_copies_stay() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    let lose = |model: usize| {
        std::fs::write(&own, format!("model = 'own-{model}'\n")).unwrap();
        account.launch();
    };
    for _ in 0..3 {
        lose(0);
    }
    assert_eq!(account.kept("config.toml").len(), 1, "the same loss again");

    // Files a person named alike are not Dure's to remove.
    let mine = account.own("config.toml.kept-mine");
    std::fs::write(&mine, "model = 'mine'\n").unwrap();
    for model in 1..8 {
        lose(model);
    }
    let kept: Vec<_> = account
        .kept("config.toml")
        .iter()
        .filter(|path| **path != mine)
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    let expected: Vec<_> = (3..8)
        .map(|model| format!("model = 'own-{model}'\n"))
        .collect();
    assert_eq!(kept, expected);
    assert!(mine.exists());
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
fn settings_saved_while_the_home_has_no_file_stay_the_accounts_own() {
    for (provider, name, own, shared) in [
        (
            "codex",
            "config.toml",
            "model = 'own'\n",
            "model = 'home'\n",
        ),
        ("claude", "settings.json", r#"{"a":1}"#, r#"{"a":2}"#),
    ] {
        let account = Account::new(provider);
        std::fs::write(account.own(name), own).unwrap();
        account.launch();
        account.launch();
        std::fs::write(account.shared(name), shared).unwrap();
        account.launch();
        assert_eq!(account.kept(name).len(), 1, "{provider}");
    }
}

#[test]
fn every_settings_file_of_both_providers_is_kept() {
    for (provider, name, shared, own) in [
        (
            "codex",
            "hooks.json",
            r#"{"hooks":{}}"#,
            r#"{"hooks":{"Stop":[]}}"#,
        ),
        ("claude", "CLAUDE.md", "Be brief.\n", "Be thorough.\n"),
        (
            "claude",
            "settings.json",
            r#"{"theme":"dark"}"#,
            r#"{"theme":"dark","enabledPlugins":{"demo@fixture":true}}"#,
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

#[test]
fn a_file_dure_cannot_read_is_kept_and_does_not_stop_the_launch() {
    let account = Account::new("claude");
    let own = account.own("settings.json");
    std::fs::write(account.shared("settings.json"), r#"{"a":1}"#).unwrap();
    account.launch();
    std::fs::write(&own, r#"{"a":2}"#).unwrap();
    std::fs::set_permissions(&own, std::fs::Permissions::from_mode(0o000)).unwrap();
    account.launch();
    assert_eq!(account.kept("settings.json").len(), 1);
    assert_eq!(std::fs::read_to_string(&own).unwrap(), r#"{"a":1}"#);
}

/// Another session of the account may save a setting right after the launch
/// wrote the file. The record must not take that setting for Dure's.
#[test]
fn a_setting_saved_before_the_launch_is_recorded_stays_the_accounts_own() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    let mut transaction = OverlayTransaction::default();
    let mut fault = FaultInjection::default();
    sync_codex_overlay_config(
        account.home.path(),
        &account.own(""),
        None,
        &mut transaction,
        &mut fault,
    )
    .unwrap();
    save(&own, &server());
    kept_settings::keep_replaced(
        reviewed_overlay_policy("codex").unwrap().settings_files,
        &account.shared(""),
        &account.own(""),
        &mut transaction,
        &mut fault,
    )
    .unwrap();
    transaction.commit().unwrap();

    account.launch();
    assert_eq!(account.kept("config.toml").len(), 1);
}

#[test]
fn a_launch_that_fails_leaves_the_account_as_it_was() {
    let account = Account::new("codex");
    let own = account.own("config.toml");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    save(&own, &server());
    let entries = || -> BTreeSet<_> {
        std::fs::read_dir(account.own(""))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect()
    };
    let (before, names) = (std::fs::read(&own).unwrap(), entries());
    let refusal = account.launch_with(Some(1), None).unwrap_err();
    assert!(!refusal.contains(TOKEN) && !refusal.contains("kept"));
    assert_eq!(std::fs::read(&own).unwrap(), before);
    assert_eq!(entries(), names);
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
    let metadata = std::fs::metadata(&path).unwrap();
    assert_eq!(metadata.mode() & 0o7777, 0o600);
    account.launch();
    assert_eq!(
        FileGeneration::from(&std::fs::metadata(&path).unwrap()),
        FileGeneration::from(&metadata),
        "an unchanged record is not written again"
    );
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

#[test]
fn launches_at_the_same_time_keep_one_copy() {
    let account = Account::new("codex");
    std::fs::write(account.shared("config.toml"), "model = 'fixture'\n").unwrap();
    account.launch();
    save(&account.own("config.toml"), &server());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| account.launch());
        }
    });
    assert_eq!(account.kept("config.toml").len(), 1);
}
