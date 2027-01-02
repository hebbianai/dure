use super::*;
use dure_app::{
    ProjectIdV1, ProjectRedactionPatternKindV1, ProjectRedactionPatternV1,
    ProjectRedactionProfileV1, ProjectRedactionRuleAuthorV1,
};
use serde_json::{Value, json};

fn facts() -> Facts {
    let mut facts = Facts {
        home: Some("/vol/frost/teal".into()),
        host: Some("blue-box".into()),
        ..Default::default()
    };
    facts.add_login("codex", "work7", "moonlight");
    facts.add_login("codex", "ice1", "tiny");
    facts.add_login("claude", "ice2", "Claude");
    facts.add_login("codex", "ice3", "새로그인계정하나");
    facts
}

#[test]
fn examples_report_only_kinds_and_lines() {
    let cases: Vec<(String, Value)> = serde_json::from_str(include_str!("examples.json")).unwrap();
    for (index, (text, expected)) in cases.iter().enumerate() {
        let found = findings(text, &facts(), None, &HashSet::new());
        if let Some(n) = expected.as_u64() {
            assert_eq!(found.len() as u64, n);
        } else {
            let rows: Vec<_> = found.iter().map(|f| json!([f.kind, f.line])).collect();
            assert_eq!(json!(rows), *expected, "case {index}");
        }
    }
}

#[test]
fn the_exact_path_and_email_must_be_in_the_commit() {
    let facts = facts();
    let text = "Use /home/moon/file.rs에서 or 'test@bluebox.dev'.";
    use Search::Contents;
    let published = HashSet::from([Contents("/home/moon"), Contents("test@bluebox.dev")]);
    assert_eq!(
        findings(text, &facts, None, &published),
        vec![Finding {
            kind: Kind::HomePath,
            line: 1
        }]
    );
    let published = HashSet::from([Contents("/home/moon/file.rs"), Contents("test@bluebox.dev")]);
    assert!(findings(text, &facts, None, &published).is_empty());
}

#[tokio::test]
async fn repository_files_at_the_cloud_commit_alone_exempt_matches() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .current_dir(root)
            .args(["-c", "user.name=Tester", "-c", "user.email=qa@example.org"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["commit", "-qm", "Start", "--allow-empty"]);
    git(&[
        "remote",
        "add",
        "origin",
        "https://github.com/moonlight/starlight",
    ]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    let text = "moonlight\n/home/lunarbird/x\nsk-12345678901234567890";
    std::fs::write(root.join("readme"), text).unwrap();
    git(&["add", "readme"]);
    git(&["commit", "-qm", "Add test file"]);
    let facts = facts();
    let check = async |provider, limit| {
        against_repository(text, &facts, None, Some(root), provider, limit).await
    };
    assert_eq!(check("codex", LIMIT).await.len(), 3);
    assert_eq!(
        check("claude", LIMIT).await,
        vec![Finding {
            kind: Kind::Key,
            line: 3
        }]
    );
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    assert_eq!(
        check("codex", LIMIT).await,
        vec![Finding {
            kind: Kind::Key,
            line: 3
        }]
    );
    assert_eq!(check("codex", Duration::ZERO).await.len(), 3);
    assert_eq!(check("antigravity", LIMIT).await.len(), 3);
}

#[test]
fn non_latin_computer_names_and_known_homes() {
    let facts = Facts {
        host: Some("달새".into()),
        home: Some("/home/runner".into()),
        ..Facts::default()
    };
    let found = findings(
        "달새에서 실행\n/home/runner/project",
        &facts,
        None,
        &HashSet::new(),
    );
    assert_eq!(
        found,
        vec![
            Finding {
                kind: Kind::PrivateHost,
                line: 1
            },
            Finding {
                kind: Kind::HomePath,
                line: 2
            },
        ]
    );
    let facts = Facts {
        home: Some("/home/settings".into()),
        ..facts
    };
    for text in [
        "route /home/settings",
        "/home/settings/profile",
        "mnt/home/settings/profile",
    ] {
        assert_eq!(findings(text, &facts, None, &HashSet::new()).len(), 1);
    }
}

#[test]
fn this_computers_home_is_found_in_every_way_to_write_its_drive() {
    let facts = Facts {
        home: Some("C:\\Users\\user".into()),
        ..facts()
    };
    for text in [
        "C:\\Users\\user\\src",
        "c:/Users/user/src",
        "/c/Users/user/src",
        "/cygdrive/c/Users/user/src",
        "/mnt/c/users/user",
        "-IC:\\Users\\user\\include",
    ] {
        let found = findings(text, &facts, None, &HashSet::new());
        assert_eq!(found.len(), 1, "{text}");
    }
    assert!(findings("/d/Users/user/src", &facts, None, &HashSet::new()).is_empty());
}

async fn named_files() -> tempfile::TempDir {
    let repo = crate::workspace_git::tests::repository().await;
    let root = repo.path();
    std::fs::create_dir(root.join("docs")).unwrap();
    std::fs::create_dir_all(root.join("src/vol/frost")).unwrap();
    for path in [
        "src/vol/frost/teal",
        "docs/blue-box",
        "docs/moon.local",
        "orchid.lan",
        "work7",
        "ivy@3birds.dev",
    ] {
        std::fs::write(root.join(path), "").unwrap();
    }
    std::fs::write(root.join("README.md"), "moonlight").unwrap();
    for args in [
        &["add", "."][..],
        &["commit", "-qm", "paths"],
        &["tag", "v0.3.98"],
    ] {
        let result = crate::workspace_git::git_output(root, args, None)
            .await
            .unwrap();
        assert!(result.status.success());
    }
    repo
}

#[tokio::test]
async fn only_committed_paths_exempt_the_occurrences_in_them() {
    let repo = named_files().await;
    let root = repo.path();
    std::fs::write(root.join("fern.lan"), "").unwrap();
    let facts = Facts {
        host: Some("blue-box.local".into()),
        ..facts()
    };
    let text = "See docs/moon.local, docs/blue-box, ivy@3birds.dev and orchid.lan.\nwork7\nblue-box\nmoon.local\nfern.lan\nother/blue-box\nwork7/file";
    let found = against_repository(text, &facts, None, Some(root), "claude", LIMIT).await;
    assert_eq!(
        found.iter().map(|f| f.line).collect::<Vec<_>>(),
        [3, 4, 5, 6, 7]
    );
    assert_eq!(
        against_repository(text, &facts, None, Some(root), "claude", Duration::ZERO)
            .await
            .len(),
        10
    );
    assert_eq!(
        against_repository(
            "src/vol/frost/teal",
            &facts,
            None,
            Some(root),
            "claude",
            LIMIT
        )
        .await
        .len(),
        1
    );
}

#[test]
fn short_computer_names_need_six_characters() {
    for (host, text) in [
        ("Beetle.local", "beetle\nBeetle.local."),
        ("silver.dept.org", "silver\nsilver.dept.org"),
    ] {
        let facts = Facts {
            host: Some(host.into()),
            ..facts()
        };
        assert_eq!(findings(text, &facts, None, &HashSet::new()).len(), 2);
    }
    let facts = Facts {
        host: Some("frost.local".into()),
        ..facts()
    };
    assert!(findings("frost", &facts, None, &HashSet::new()).is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn older_git_supports_cloud_task_and_release_checks() {
    use crate::pull_requests::releases::{ReleaseCache, ReleaseRead};
    const COMMIT: &str = "DURE_TEST_OLD_GIT_COMMIT";
    // Run with a private PATH so parallel tests keep their own Git.
    if let Ok(commit) = std::env::var(COMMIT) {
        let dir = std::env::current_dir().unwrap();
        let root = dir.as_path();
        let found = against_repository(
            "orchid.lan\nmoonlight",
            &facts(),
            None,
            Some(root),
            "claude",
            LIMIT,
        )
        .await;
        let cache = ReleaseCache::default();
        let mut read = ReleaseRead::new(&cache);
        let tag = read
            .first_containing(root.join(".git").to_str().unwrap(), &commit)
            .await;
        assert_eq!((found.len(), tag.as_deref()), (0, Some("v0.3.98")));
        return;
    }
    let repo = named_files().await;
    let root = repo.path();
    crate::fixture_executable::write_fixture_executable(
        root.join("git"),
        r#"#!/bin/sh
for arg do
    case "$arg" in --no-lazy-fetch|*orchid.lan*|*moonlight*) exit 129;; esac
done
test "$GIT_NO_LAZY_FETCH $GIT_ALLOW_PROTOCOL" = "1 none" || exit 1
PATH="${PATH#*:}" exec git "$@"
"#,
    );
    let path = std::env::var_os("PATH").unwrap();
    let paths = std::iter::once(root.to_owned()).chain(std::env::split_paths(&path));
    assert!(
        std::process::Command::new(std::env::current_exe().unwrap())
            .arg("older_git_supports_cloud_task_and_release_checks")
            .current_dir(root)
            .env(COMMIT, base(root, "claude").await.unwrap())
            .env("PATH", std::env::join_paths(paths).unwrap())
            .status()
            .unwrap()
            .success()
    );
}

#[test]
fn new_confirms_the_exact_utf8_prompt() {
    let example: Value = serde_json::from_str(include_str!("digest.json")).unwrap();
    let prompt = example["note"].as_str().unwrap();
    assert_eq!(
        dure_app::AgentSpawnPromptDigestV1::sha256(prompt).as_str(),
        example["digest"]
    );
}

#[test]
fn full_list_fits_the_backend_transport() {
    let findings = [Finding {
        kind: Kind::HomePath,
        line: 12,
    }; MAX];
    let error = refusal("claude", &findings);
    assert!(error.message.len() <= 512);
    assert_eq!(error.details.unwrap()["findings"], json!(findings));
}

#[test]
fn project_redaction_profile_rules_always_block_cloud_and_never_leak_values() {
    let mut profile = ProjectRedactionProfileV1::empty(ProjectIdV1::new("proj-a").unwrap(), 1000);
    profile
        .upsert_pattern(
            ProjectRedactionPatternV1 {
                name: "corp-url".into(),
                kind: ProjectRedactionPatternKindV1::Wildcard,
                pattern: "https://*.corp.example".into(),
                case_sensitive: false,
                replacement: None,
                added_by: Some(ProjectRedactionRuleAuthorV1::Person),
            },
            1000,
        )
        .unwrap();
    profile
        .upsert_pattern(
            ProjectRedactionPatternV1 {
                name: "secret-dir".into(),
                kind: ProjectRedactionPatternKindV1::Wildcard,
                pattern: "*/secret-project".into(),
                case_sensitive: true,
                replacement: None,
                added_by: Some(ProjectRedactionRuleAuthorV1::Person),
            },
            1000,
        )
        .unwrap();

    // Even if the values were "published", project redaction rules are never exempted.
    let published = HashSet::from([
        Search::Contents("https://api.corp.example/login"),
        Search::Contents("/srv/secret-project/file"),
    ]);
    let text = "Hello world\nCheck https://api.corp.example/login\nRead /srv/secret-project/file";
    let found = findings(text, &Facts::default(), Some(&profile), &published);
    assert_eq!(
        found,
        vec![
            Finding {
                kind: Kind::ProjectRule,
                line: 2
            },
            Finding {
                kind: Kind::ProjectRule,
                line: 3
            },
        ]
    );

    let err = refusal("codex", &found);
    let msg = &err.message;
    assert!(!msg.contains("api.corp.example"), "{msg}");
    assert!(!msg.contains("secret-project"), "{msg}");
    assert!(
        msg.contains("Line 2 has a project redaction match"),
        "{msg}"
    );
    assert!(msg.contains("line 3 a project redaction match"), "{msg}");

    // Known redaction markers emitted by `dure redact` (including a rule name
    // ending in `.internal`) do not cause false-positive cloud refusals.
    let mut dotted = ProjectRedactionProfileV1::empty(ProjectIdV1::new("proj-a").unwrap(), 1000);
    dotted
        .upsert_pattern(
            ProjectRedactionPatternV1 {
                name: "corp.internal".into(),
                kind: ProjectRedactionPatternKindV1::Wildcard,
                pattern: "*.corp.internal".into(),
                case_sensitive: false,
                replacement: None,
                added_by: Some(ProjectRedactionRuleAuthorV1::Person),
            },
            1000,
        )
        .unwrap();
    assert!(
        findings(
            "Connect to [redacted:corp.internal]",
            &Facts::default(),
            Some(&dotted),
            &HashSet::new()
        )
        .is_empty()
    );

    // Path wildcards catch percent-encoded, +, @, Hangul segments, and `?` suffixes;
    // URL wildcards catch userinfo (`user@host`), Korean particles, `+`, and `@`;
    // bare wildcards match inside `%XX` and `+`-joined query values.
    let mut extended = ProjectRedactionProfileV1::empty(ProjectIdV1::new("proj-ext").unwrap(), 100);
    for (name, pat) in [
        ("tenants", "/srv/tenants/*"),
        ("corp-url", "https://*.corp.example"),
        ("tenant-q", "/srv/tenant?"),
        ("bare-host", "*.corp.example"),
        ("vendor-tok", "acme-*"),
    ] {
        extended
            .upsert_pattern(
                ProjectRedactionPatternV1 {
                    name: name.into(),
                    kind: ProjectRedactionPatternKindV1::Wildcard,
                    pattern: pat.into(),
                    case_sensitive: false,
                    replacement: None,
                    added_by: Some(ProjectRedactionRuleAuthorV1::Person),
                },
                100,
            )
            .unwrap();
    }
    for line in [
        "Inspect /srv/tenants/acme%20corp/plan",
        "Inspect /srv/tenants/홍길동/plan.md",
        "Inspect /srv/tenants/team+a@b/doc",
        "Open https://bob@db.corp.example/x",
        "https://db.corp.example에 접속",
        "주소는https://db.corp.example",
        "git+https://db.corp.example/repo",
        "pkg@https://db.corp.example/x",
        "Read /srv/tenant1/file",
        "Read /srv/tenant1에",
        "next=https%3A%2F%2Fdb.corp.example%2Flogin",
        "q=foo+acme-corp",
    ] {
        assert_eq!(
            findings(line, &Facts::default(), Some(&extended), &HashSet::new()),
            vec![Finding {
                kind: Kind::ProjectRule,
                line: 1
            }],
            "expected cloud finding for {line:?}"
        );
    }
}

#[test]
fn clean_cache_ignores_stale_revision_after_forget() {
    let clean = Clean::default();
    let rev_before = clean.revision();
    clean.forget();
    assert_ne!(clean.revision(), rev_before);

    let checked = Checked {
        digest: dure_app::AgentSpawnPromptDigestV1::sha256("hello"),
        provider: "codex".into(),
        project: "proj-a".into(),
        confirmed: false,
    };
    clean.keep_if_revision(checked.clone(), rev_before);
    assert!(
        !clean.holds(&checked),
        "stale clean entry from before forget() must not be kept"
    );

    let rev_now = clean.revision();
    clean.keep_if_revision(checked.clone(), rev_now);
    assert!(clean.holds(&checked));
}
