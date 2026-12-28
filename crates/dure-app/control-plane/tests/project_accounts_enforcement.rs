//! Architectural enforcement test for per-project allowed account sets (#4643, #3734).
//!
//! Lists EVERY production site in `dure-control-plane` that picks an account,
//! observes a recovery pool, checks an account/provider move boundary, or moves
//! an agent between projects, and fails if:
//! 1. A new call site is added anywhere in `control-plane/src/` without going
//!    through `project_accounts` and being registered here.
//! 2. Any registered site stops calling `project_accounts` (or its audited
//!    single owner).
//! 3. Any production file outside `project_accounts.rs` bypasses
//!    `project_accounts` by calling raw `cross_provider_move_boundary(`,
//!    `.may_move_with(`, `prepare_agent_recovery(`,
//!    `reselect_agent_recovery_target(`, or `prepare_agent_recovery_turn(`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Every production file under `crates/dure-app/control-plane/src/` that picks
/// an account, evaluates a move/start boundary, or moves an agent between
/// projects.
///
/// Each entry states whether it calls `crate::project_accounts::` directly
/// (`true`) or delegates strictly to an audited owner in this table (`false`,
/// with the delegated symbol that must be present).
const AUDITED_SITES: &[(&str, bool, Option<&str>)] = &[
    // Automatic & explicit agent starts, cloud starts, cross-project helpers.
    ("agent_spawn_preview.rs", true, None),
    // Automatic account selection (New, cloud `for_cloud`, limit moves, suggestions).
    ("agent_spawn_preview/account.rs", true, None),
    // Auto provider choice (`providerId: "auto"`).
    ("agent_spawn_preview/provider.rs", true, None),
    // Auto provider suggestion (`agent_spawn.suggest_provider`).
    ("agent_spawn_preview/provider/suggest.rs", true, None),
    // Cloud destination choice (`agent_spawn.choose_place`) and blocked-account hint.
    ("agent_start/destination.rs", true, None),
    // Automatic account recovery (same-provider + cross-provider `go_on_with`).
    ("agent_recovery.rs", true, None),
    // Recovery pool observation (used by recovery, New account choice, and moves).
    ("provider_credential_profile.rs", true, None),
    // Manual / CLI / recovery account switches and cloud resumes.
    ("agent_runtime_transition_apply/admission.rs", true, None),
    // Repair/replacement successor account switches.
    ("agent_runtime_transition_apply/replacement.rs", true, None),
    // Cross-provider moves (`go_on_with` / explicit provider move).
    (
        "agent_runtime_transition_apply/provider_move.rs",
        true,
        None,
    ),
    // Moving an agent between projects (widening refusal for CLI/agent).
    ("agent_runtime_transition_apply/project_move.rs", true, None),
    // Recovery turn preparation (passes effective per-project policy from `agent_recovery.rs`).
    (
        "agent_conversation.rs",
        false,
        Some("prepare_agent_recovery_turn_with_policy("),
    ),
    // Limit-move offer picker (delegates to `agent_spawn_preview::candidate`
    // and checks every member's project set via `project_accounts::`).
    ("phone_hub/limit_moves.rs", true, None),
    // Phone hub recovery hold projection (calls `project_accounts::recovery_hold_for_attempt`).
    ("phone_hub/recovery.rs", true, None),
    // Recovery suggestion & pin/waits API (calls `project_accounts::` + `candidate`).
    ("provider_recovery_api.rs", true, None),
    // Lead usage notice recovery pool look (calls `project_accounts::` + `observe_pool`).
    ("account_usage/lead_notices.rs", true, None),
    // Apply-time spawn re-check and `workflow.delegate_once` launch check.
    ("lib.rs", true, None),
];

/// Account-picking / move-boundary patterns that must NEVER appear in an
/// unaudited production file under `crates/dure-app/control-plane/src/`.
const TRACKED_PATTERNS: &[&str] = &[
    "best_launch_account(",
    "best_provider_for_launch(",
    "observe_pool(",
    "observe_recovery_pool(",
    "cross_provider_move_boundary(",
    "may_move_with(",
    "prepare_agent_recovery(",
    "prepare_agent_recovery_with_policy(",
    "reselect_agent_recovery_target(",
    "reselect_agent_recovery_target_with_policy(",
    "prepare_agent_recovery_turn(",
    "prepare_agent_recovery_turn_with_policy(",
    "agent_spawn_preview::candidate(",
    "agent_spawn_preview::for_cloud(",
    "workflow_launch::launch_independent(",
    "AgentRuntimeWorkspaceMoveV1",
];

/// Raw boundary/store calls that bypass per-project account sets and must not
/// appear in any production file outside `project_accounts.rs`.
const FORBIDDEN_RAW_CALLS: &[&str] = &[
    "cross_provider_move_boundary(",
    ".may_move_with(",
    ".prepare_agent_recovery(",
    ".reselect_agent_recovery_target(",
    ".prepare_agent_recovery_turn(",
];

fn src_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn collect_production_files(dir: &Path, root: &Path, out: &mut BTreeMap<String, String>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .expect("read control-plane/src")
        .map(|entry| entry.expect("dir entry"))
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if matches!(name.as_str(), "workflow_tests" | "tests") || name.ends_with("_tests") {
                continue;
            }
            collect_production_files(&path, root, out);
            continue;
        }
        if !name.ends_with(".rs")
            || name.ends_with("_tests.rs")
            || name == "tests.rs"
            || name == "workflow_tests.rs"
        {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .expect("relative path")
            .to_string_lossy()
            .replace('\\', "/");
        let source = fs::read_to_string(&path).expect("read rs file");
        let prod_only = strip_cfg_test_tail(&source);
        out.insert(rel, prod_only.to_owned());
    }
}

/// Strips a trailing `#[cfg(test)]` module from a production file so inline
/// unit tests do not count as production call sites.
fn strip_cfg_test_tail(source: &str) -> &str {
    let mut offset = 0;
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed == "#[cfg(test)]" {
            let rest = &source[offset..];
            let next_non_empty = rest
                .lines()
                .skip(1)
                .map(str::trim)
                .find(|line| !line.is_empty());
            if next_non_empty.is_some_and(|line| line.starts_with("mod ") && line.contains('{')) {
                return &source[..offset];
            }
        }
        offset += line.len() + 1;
    }
    source
}

#[test]
fn every_account_picking_site_is_audited_and_asks_project_accounts() {
    let root = src_root();
    let mut files = BTreeMap::new();
    collect_production_files(&root, &root, &mut files);

    // 1. Verify the single backend owner itself delegates to `dure_app`'s
    // single pure decision functions.
    let owner = files
        .get("project_accounts.rs")
        .expect("project_accounts.rs must exist");
    for required in [
        "decide_account_start(",
        "decide_account_move(",
        "effective_recovery_policy(",
        "project_move_allowed_without_person(",
    ] {
        assert!(
            owner.contains(required),
            "project_accounts.rs must delegate to dure_app::{required}"
        );
    }

    let audited_map: BTreeMap<&str, (bool, Option<&str>)> = AUDITED_SITES
        .iter()
        .map(|&(file, direct, delegated)| (file, (direct, delegated)))
        .collect();

    // 2. Every audited site must exist and still route through `project_accounts`.
    for &(file, calls_project_accounts_directly, delegated) in AUDITED_SITES {
        let source = files
            .get(file)
            .unwrap_or_else(|| panic!("audited account-picking file missing: {file}"));
        if calls_project_accounts_directly {
            assert!(
                source.contains("project_accounts::"),
                "audited file `{file}` no longer calls `project_accounts::`"
            );
        } else {
            let expected = delegated.expect("delegated symbol");
            assert!(
                source.contains(expected),
                "audited delegating file `{file}` no longer calls `{expected}`"
            );
        }
    }

    // 3. No unaudited production file may call any tracked account-picking or
    // move-boundary symbol, and no production file outside `project_accounts.rs`
    // may call raw bypass functions.
    let mut unaudited_hits = BTreeSet::new();
    let mut raw_bypass_hits = Vec::new();
    for (rel, source) in &files {
        if rel == "project_accounts.rs" {
            continue;
        }
        for pattern in FORBIDDEN_RAW_CALLS {
            if source.contains(pattern) {
                raw_bypass_hits.push(format!("{rel}: calls raw `{pattern}`"));
            }
        }
        if audited_map.contains_key(rel.as_str()) {
            continue;
        }
        for pattern in TRACKED_PATTERNS {
            if source.contains(pattern) {
                unaudited_hits.insert(format!("{rel} (matches `{pattern}`)"));
            }
        }
    }

    assert!(
        raw_bypass_hits.is_empty(),
        "Production files bypassed `project_accounts` with raw calls:\n{}",
        raw_bypass_hits.join("\n")
    );
    assert!(
        unaudited_hits.is_empty(),
        "Found new account-picking / boundary call site(s) not routed through `project_accounts` \
         and listed in `AUDITED_SITES`:\n{}",
        unaudited_hits.into_iter().collect::<Vec<_>>().join("\n")
    );
}
