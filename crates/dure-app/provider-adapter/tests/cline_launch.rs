#![cfg(unix)]

use dure_app::{ProviderIdV1, ProviderPermissionModeV1};
use dure_provider_adapter::{
    NativeProviderConversationReference, native_provider_launch_plan_with_initial_prompt,
};
use std::{path::Path, process::Command};

#[path = "../../control-plane/src/fixture_executable.rs"]
mod fixture_executable;

fn cline_launch(
    export: &str,
    conversation: NativeProviderConversationReference<'_>,
    prompt: Option<&str>,
) -> std::process::Output {
    let root = tempfile::tempdir().unwrap();
    let cli = root.path().join("cline fixture");
    fixture_executable::write_fixture_executable(
        &cli,
        r#"#!/bin/sh
if [ "$1" = history ]; then
  if [ "$2" = --help ]; then
    echo "List task history"
    if [ "$EXPORT" = yes ]; then echo "  export [options] <sessionId>  Export a session"; fi
    exit 0
  fi
  if [ "$EXPORT" = no ]; then touch unexpected-command; exit 1; fi
  if [ "$*" != "history export 1798498227582_saved --output /dev/null" ]; then
    printf 'context\npermission denied\n' >&2
    exit 1
  fi
  exit 0
fi
printf '%s\n' "$@"
"#,
    );
    let integration = dure_app::managed_hook_integration_v1(
        "cline",
        root.path(),
        Path::new("/opt/dure/hmux-runtime"),
    )
    .unwrap()
    .expect("Cline must check saved sessions before starting");
    let script = std::str::from_utf8(&integration.files.last().unwrap().contents).unwrap();
    let folder = root.path().join(".cline/data/sessions/1798498227582_large");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("1798498227582_large.messages.json"), "{}").unwrap();
    let plan = native_provider_launch_plan_with_initial_prompt(
        &ProviderIdV1::new("cline").unwrap(),
        &ProviderPermissionModeV1::Default,
        None,
        None,
        conversation,
        prompt,
    )
    .unwrap()
    .unwrap();
    let output = Command::new("/bin/sh")
        .args(["-c", script, "launcher"])
        .current_dir(root.path())
        .env("HOME", root.path())
        .env("EXPORT", export)
        .arg(&cli)
        .args(plan.arguments)
        .output()
        .unwrap();
    assert!(!root.path().join("unexpected-command").exists());
    output
}

use NativeProviderConversationReference::{Exact, Fresh};

#[test]
fn cline_without_history_export_starts_as_before() {
    let old = cline_launch("no", Exact("1798498227582_saved"), None);
    assert!(old.status.success());
    assert!(old.stdout.ends_with(b"--id\n1798498227582_saved\n"));
}

#[test]
fn cline_never_opens_the_editor_for_a_missing_session() {
    let missing = cline_launch("yes", Exact("1798498227582_other"), None);
    assert!(!missing.status.success());
    assert!(missing.stdout.is_empty());
    assert_eq!(
        String::from_utf8(missing.stderr).unwrap(),
        "Checking Cline session…\nCould not open the requested Cline session.\npermission denied\n"
    );
}

#[test]
fn cline_checks_saved_messages_only_when_resuming() {
    let large = cline_launch("yes", Exact("1798498227582_large"), None);
    assert!(
        large.status.success(),
        "a local record needs no HTML export"
    );
    let saved = cline_launch("yes", Exact("1798498227582_saved"), None);
    assert!(saved.status.success());
    assert_eq!(saved.stdout, b"--tui\n--id\n1798498227582_saved\n");
    let fresh = cline_launch("yes", Fresh, Some("--id"));
    assert!(fresh.status.success());
    assert!(fresh.stderr.is_empty());
    assert_eq!(fresh.stdout, b"--tui\n--\n\n--id\n");
}
