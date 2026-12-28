#![cfg(unix)]

use dure_app::{ProviderIdV1, ProviderPermissionModeV1};
use dure_provider_adapter::{
    NativeProviderConversationReference, native_provider_launch_plan_with_initial_prompt,
};
use std::{path::Path, process::Command};

#[path = "../../control-plane/src/fixture_executable.rs"]
mod fixture_executable;

#[test]
fn cline_never_opens_the_editor_for_a_missing_session() {
    let root = tempfile::tempdir().unwrap();
    let cli = root.path().join("cline fixture");
    fixture_executable::write_fixture_executable(
        &cli,
        r#"#!/bin/sh
if [ "$1" = history ]; then
  test "$*" = "history export 1798498227582_saved --output /dev/null" || exit 1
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
    let run = |conversation, prompt| {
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
        Command::new("/bin/sh")
            .args(["-c", script, "launcher"])
            .arg(&cli)
            .args(plan.arguments)
            .output()
            .unwrap()
    };
    use NativeProviderConversationReference::{Exact, Fresh};
    let missing = run(Exact("1798498227582_other"), None);
    assert!(!missing.status.success());
    assert!(missing.stdout.is_empty());
    let saved = run(Exact("1798498227582_saved"), None);
    assert!(saved.status.success());
    assert_eq!(
        saved.stdout,
        b"--tui\n--auto-approve=false\n--id\n1798498227582_saved\n"
    );
    let fresh = run(Fresh, Some("--id"));
    assert!(fresh.status.success());
    assert_eq!(fresh.stdout, b"--tui\n--auto-approve=false\n--\n\n--id\n");
}
