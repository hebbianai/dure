use super::*;
use dure_app::{
    ProjectRedactionPatternKindV1, ProjectRedactionPatternV1, ProjectRedactionRuleAuthorV1,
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
    let published = HashSet::from(["/home/moon", "test@bluebox.dev"]);
    assert_eq!(
        findings(text, &facts, None, &published),
        vec![Finding {
            kind: Kind::HomePath,
            line: 1
        }]
    );
    let published = HashSet::from(["/home/moon/file.rs", "test@bluebox.dev"]);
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
fn non_latin_computer_names_and_placeholder_home_names() {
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
        vec![Finding {
            kind: Kind::PrivateHost,
            line: 1
        }]
    );
}

#[test]
fn project_redaction_profile_rules_always_block_cloud_and_never_leak_values() {
    let mut profile =
        ProjectRedactionProfileV1::empty(ProjectIdV1::new("proj-alpha").unwrap(), 1000);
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
                added_by: Some(ProjectRedactionRuleAuthorV1::Agent),
            },
            1000,
        )
        .unwrap();

    let text = "ok line\nopen https://api.corp.example/login\nread /srv/secret-project/file";
    let published = HashSet::from(["https://api.corp.example/login", "/srv/secret-project/file"]);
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
    // URL wildcards catch userinfo (`user@host`).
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
