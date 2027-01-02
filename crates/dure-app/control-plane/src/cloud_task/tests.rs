use super::*;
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
        let found = findings(text, &facts(), &HashSet::new());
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
        findings(text, &facts, &published),
        vec![Finding {
            kind: Kind::HomePath,
            line: 1
        }]
    );
    let published = HashSet::from(["/home/moon/file.rs", "test@bluebox.dev"]);
    assert!(findings(text, &facts, &published).is_empty());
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
    let check =
        async |provider, limit| against_repository(text, &facts, Some(root), provider, limit).await;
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
