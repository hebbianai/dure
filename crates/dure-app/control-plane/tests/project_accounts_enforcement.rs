//! Architectural enforcement test for per-project allowed account sets (#4643, #3734).
//!
//! Lists EVERY production site in the backend and provider runtime that picks an account,
//! reads the global recovery policy, computes signed-out automatic switches,
//! observes a recovery pool, checks an account/provider move boundary, or moves
//! an agent between projects, with EXACT per-file counts for every tracked
//! pattern.
//!
//! Fails if:
//! 1. A new call site is added in either source tree — even inside
//!    an already-listed file such as `lib.rs` — without being audited here.
//! 2. Any enforced site stops calling `project_accounts::` (or its audited
//!    single owner).
//! 3. Any production file outside `project_accounts.rs` calls a raw bypass
//!    function (`cross_provider_move_boundary(`, `.may_move_with(`,
//!    `.prepare_agent_recovery(`, `.reselect_agent_recovery_target(`,
//!    `.prepare_agent_recovery_turn(`, or `.agent_signed_out_switches*(`).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SiteRole {
    /// Routes account selection, move admission, or recovery policy directly
    /// through `crate::project_accounts::`.
    Enforced,
    /// Delegates strictly to a single audited owner symbol.
    Delegates(&'static str),
    /// Display-only: reads the global recovery policy only to show or report
    /// status, never to pick or move an account.
    DisplayOnly,
}

struct AuditedSite {
    file: &'static str,
    role: SiteRole,
    /// Exact non-zero counts of `TRACKED_PATTERNS` in this production file.
    counts: &'static [(&'static str, usize)],
}

/// Every production file under the backend and provider source roots that picks
/// an account, reads the global recovery policy, evaluates a move/start
/// boundary, or moves an agent between projects.
const AUDITED_SITES: &[AuditedSite] = &[
    // Lead usage notice recovery pool look (calls `project_accounts::` + `observe_pool`).
    AuditedSite {
        file: "account_usage/lead_notices.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::effective_recovery_policy_for_agent(", 1),
            (".needs_check()", 2),
            ("observe_pool(", 1),
            (".provider_recovery_policy(", 1),
        ],
    },
    // Recovery turn preparation (passes effective per-project policy from `agent_recovery.rs`).
    AuditedSite {
        file: "provider-runtime/agent_conversation.rs",
        role: SiteRole::Delegates("prepare_agent_recovery_turn_with_policy("),
        counts: &[("prepare_agent_recovery_turn_with_policy(", 1)],
    },
    // Automatic account recovery (same-provider + cross-provider `go_on_with`).
    AuditedSite {
        file: "agent_recovery.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::effective_set_for_agent(", 1),
            ("project_accounts::effective_recovery_policy_for_agent(", 8),
            (".needs_check()", 7),
            ("observe_pool(", 3),
            ("observe_recovery_pool(", 1),
            ("prepare_agent_recovery_with_policy(", 1),
            ("reselect_agent_recovery_target_with_policy(", 4),
            (".provider_recovery_policy(", 10),
        ],
    },
    // Manual / CLI / recovery account switches and cloud resumes.
    AuditedSite {
        file: "agent_runtime_transition_apply/admission.rs",
        role: SiteRole::Enforced,
        counts: &[("project_accounts::check_agent_account_switch(", 1)],
    },
    // Moving an agent between projects (widening refusal for CLI/agent).
    AuditedSite {
        file: "agent_runtime_transition_apply/project_move.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::check_project_move(", 1),
            ("AgentRuntimeWorkspaceMoveV1", 2),
        ],
    },
    // Cross-provider moves (`go_on_with` / explicit provider move).
    AuditedSite {
        file: "agent_runtime_transition_apply/provider_move.rs",
        role: SiteRole::Enforced,
        counts: &[
            (".keep_refusal(", 1),
            ("project_accounts::effective_set_for_agent(", 1),
            (".needs_check()", 2),
            (".provider_recovery_policy(", 2),
            ("decide_account_move(", 1),
        ],
    },
    // Repair/replacement successor account switches.
    AuditedSite {
        file: "agent_runtime_transition_apply/replacement.rs",
        role: SiteRole::Enforced,
        counts: &[("project_accounts::check_agent_account_switch(", 1)],
    },
    // Automatic & explicit agent starts, cloud starts, cross-project helpers.
    AuditedSite {
        file: "agent_spawn_preview.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::check_conversation_resume(", 1),
            ("project_accounts::effective_set_for_start(", 1),
            ("project_accounts::check_account_start(", 4),
            (".needs_check()", 3),
        ],
    },
    // Automatic account selection (New, cloud `for_cloud`, limit moves, suggestions).
    AuditedSite {
        file: "agent_spawn_preview/account.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::effective_set_for_agent(", 1),
            ("project_accounts::allowed_start_logins(", 1),
            ("project_accounts::build_effective_policy(", 2),
            ("project_accounts::effective_set_for_start(", 1),
            ("project_accounts::check_account_start(", 3),
            (".needs_check()", 1),
            ("best_launch_account(", 1),
            ("observe_pool(", 1),
            ("observe_recovery_pool(", 1),
            (".provider_recovery_policy(", 2),
        ],
    },
    // Auto provider choice (`providerId: "auto"`).
    AuditedSite {
        file: "agent_spawn_preview/provider.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::allowed_start_logins(", 1),
            (
                "project_accounts::effective_set_for_start_optional_project(",
                1,
            ),
            ("project_accounts::check_account_start(", 1),
            (".needs_check()", 1),
            ("best_provider_for_launch(", 1),
            (".provider_recovery_policy(", 1),
        ],
    },
    // Work level defaults are scoped to the target and its allowed logins.
    AuditedSite {
        file: "agent_spawn_preview/provider/catalog_levels.rs",
        role: SiteRole::Enforced,
        counts: &[("project_accounts::effective_set_in(", 1)],
    },
    // Auto provider suggestion (`agent_spawn.suggest_provider`).
    AuditedSite {
        file: "agent_spawn_preview/provider/suggest.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::effective_set_for_project(", 1),
            ("project_accounts::effective_set_in(", 1),
        ],
    },
    // Cloud destination choice (`agent_spawn.choose_place`), blocked-account hint,
    // and the other login a refused cloud start offers (`alternative`).
    AuditedSite {
        file: "agent_start/destination.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::build_effective_policy(", 1),
            ("project_accounts::effective_set_for_start(", 2),
            ("project_accounts::check_account_start(", 2),
            (".needs_check()", 1),
            ("agent_spawn_preview::for_cloud(", 1),
            (".provider_recovery_policy(", 1),
        ],
    },
    // Queued start room observation (routes `observe_recovery_pool` through `project_accounts::`).
    AuditedSite {
        file: "agent_start_queue.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::build_effective_policy(", 1),
            ("project_accounts::effective_set_for_start(", 1),
            (".needs_check()", 1),
            ("observe_recovery_pool(", 1),
        ],
    },
    // Apply-time spawn re-check and `workflow.delegate_once` launch check.
    AuditedSite {
        file: "lib.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::effective_set_for_agent(", 1),
            ("project_accounts::check_conversation_resume(", 1),
            ("project_accounts::effective_set_for_start(", 1),
            ("project_accounts::check_account_start(", 2),
            (".needs_check()", 3),
            ("workflow_launch::launch_independent(", 1),
        ],
    },
    // Display-only: reports whether global recovery is on for an unattempted limit stop.
    AuditedSite {
        file: "limit_stop.rs",
        role: SiteRole::DisplayOnly,
        counts: &[(".provider_recovery_policy(", 1)],
    },
    // Schedule history projects the same refusal as launch admission.
    AuditedSite {
        file: "schedule_runtime/observation.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::effective_set_for_project(", 1),
            ("project_accounts::check_account_start(", 1),
        ],
    },
    // New Agent on the phone must check even projects with no set.
    AuditedSite {
        file: "phone_hub/new_agents.rs",
        role: SiteRole::Enforced,
        counts: &[
            (".keep_refusal(", 1),
            ("project_accounts::effective_set_in(", 1),
            (".needs_check()", 1),
        ],
    },
    // Limit-move offer picker (delegates to `agent_spawn_preview::candidate`
    // and checks every member's project set via `project_accounts::`).
    AuditedSite {
        file: "phone_hub/limit_moves.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::effective_set_for_agent(", 1),
            ("project_accounts::check_account_start(", 1),
            ("agent_spawn_preview::candidate(", 1),
        ],
    },
    // Phone hub recovery hold and signed-out switch projection.
    AuditedSite {
        file: "phone_hub/recovery.rs",
        role: SiteRole::Enforced,
        counts: &[("project_accounts::signed_out_switches(", 2)],
    },
    // Phone hub signed-out recovery alert watch.
    AuditedSite {
        file: "phone_hub/watch.rs",
        role: SiteRole::Enforced,
        counts: &[("project_accounts::signed_out_switches_on(", 1)],
    },
    // Recovery pool observation (used by recovery, New account choice, and moves).
    AuditedSite {
        file: "provider-runtime/provider_credential_profile.rs",
        role: SiteRole::Delegates("dure_app::decide_account_move("),
        counts: &[
            (".needs_check()", 6),
            ("observe_recovery_pool(", 1),
            ("decide_account_move(", 1),
        ],
    },
    // Recovery API: enforces `project_accounts::` for waits/holds/switches;
    // the single `.provider_recovery_policy(` is display-only (`provider_recovery.get`).
    AuditedSite {
        file: "provider_recovery_api.rs",
        role: SiteRole::Enforced,
        counts: &[
            ("project_accounts::signed_out_switches(", 1),
            ("project_accounts::effective_recovery_policy_for_agent(", 1),
            (".provider_recovery_policy(", 1),
        ],
    },
];

/// Account-picking, global recovery list, signed-out switch, and move-boundary
/// patterns counted per production file under the backend and provider source roots.
const TRACKED_PATTERNS: &[&str] = &[
    ".keep_refusal(",
    "project_accounts::effective_set_for_agent(",
    "project_accounts::effective_set_for_project(",
    "project_accounts::check_conversation_resume(",
    "best_launch_account(",
    ".needs_check()",
    "project_accounts::effective_set_in(",
    "project_accounts::effective_recovery_policy_for_agent(",
    "project_accounts::check_agent_account_switch(",
    "project_accounts::check_project_move(",
    "project_accounts::check_account_start(",
    "project_accounts::effective_set_for_start(",
    "project_accounts::build_effective_policy(",
    "project_accounts::signed_out_switches(",
    "project_accounts::signed_out_switches_on(",
    "project_accounts::effective_set_for_start_optional_project(",
    "project_accounts::allowed_start_logins(",
    "best_provider_for_launch(",
    "observe_pool(",
    "observe_recovery_pool(",
    "decide_account_move(",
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
    ".provider_recovery_policy(",
    "agent_signed_out_switches",
];

/// Raw boundary/store calls that bypass per-project account sets and must not
/// appear in any production file outside `project_accounts.rs`.
const FORBIDDEN_RAW_CALLS: &[&str] = &[
    "cross_provider_move_boundary(",
    ".may_move_with(",
    ".prepare_agent_recovery(",
    ".reselect_agent_recovery_target(",
    ".prepare_agent_recovery_turn(",
    ".agent_signed_out_switches(",
    ".agent_signed_out_switches_with(",
    ".agent_signed_out_switches_with_policies(",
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
    let runtime = Path::new(env!("CARGO_MANIFEST_DIR")).join("../provider-runtime/src");
    let mut providers = BTreeMap::new();
    collect_production_files(&runtime, &runtime, &mut providers);
    for (path, source) in providers {
        assert!(
            files
                .insert(format!("provider-runtime/{path}"), source)
                .is_none()
        );
    }

    // 1. Verify the single backend owner itself delegates to `dure_app`'s
    // single pure decision functions.
    let owner = files
        .get("project_accounts.rs")
        .expect("project_accounts.rs must exist");
    for required in [
        ".keep_refusal(",
        "list_account_keeps(",
        "decide_account_start(",
        "effective_recovery_policy(",
        "project_move_allowed_without_person(",
    ] {
        assert!(
            owner.contains(required),
            "project_accounts.rs must delegate to dure_app::{required}"
        );
    }

    // Both move sites use the domain decision directly.
    assert!(!owner.contains("decide_account_move("));

    let tracked_set: BTreeSet<&str> = TRACKED_PATTERNS.iter().copied().collect();
    let mut expected_counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();

    // 2. Every audited site must exist, honor its role, and list only valid
    // non-zero tracked patterns without duplicates.
    let mut seen_files = BTreeSet::new();
    for site in AUDITED_SITES {
        assert!(
            seen_files.insert(site.file),
            "duplicate audited site entry: {}",
            site.file
        );
        let source = files
            .get(site.file)
            .unwrap_or_else(|| panic!("audited account-picking file missing: {}", site.file));
        match site.role {
            SiteRole::Enforced => {
                assert!(
                    source.contains("project_accounts::"),
                    "audited enforced file `{}` no longer calls `project_accounts::`",
                    site.file
                );
            }
            SiteRole::Delegates(symbol) => {
                assert!(
                    source.contains(symbol),
                    "audited delegating file `{}` no longer calls `{symbol}`",
                    site.file
                );
            }
            SiteRole::DisplayOnly => {}
        }
        for &(pattern, count) in site.counts {
            assert!(
                tracked_set.contains(pattern),
                "audited file `{}` references untracked pattern `{pattern}`",
                site.file
            );
            assert!(
                count > 0,
                "audited file `{}` lists zero count for `{pattern}`",
                site.file
            );
            assert!(
                expected_counts
                    .insert((site.file, pattern), count)
                    .is_none(),
                "duplicate pattern `{pattern}` in audited file `{}`",
                site.file
            );
        }
    }

    // 3. Every production file outside `project_accounts.rs` must have zero raw
    // bypass calls and must match the exact per-file counts for every tracked
    // pattern.
    let mut raw_bypass_hits = Vec::new();
    let mut count_mismatches = Vec::new();
    for (rel, source) in &files {
        if rel == "project_accounts.rs" {
            continue;
        }
        for pattern in FORBIDDEN_RAW_CALLS {
            if source.contains(pattern) {
                raw_bypass_hits.push(format!("{rel}: calls raw `{pattern}`"));
            }
        }
        for &pattern in TRACKED_PATTERNS {
            let actual = source.matches(pattern).count();
            let expected = expected_counts
                .get(&(rel.as_str(), pattern))
                .copied()
                .unwrap_or(0);
            if actual != expected {
                count_mismatches.push(format!(
                    "{rel}: `{pattern}` expected {expected}, found {actual}"
                ));
            }
        }
    }

    assert!(
        raw_bypass_hits.is_empty(),
        "Production files bypassed `project_accounts` with raw calls:\n{}",
        raw_bypass_hits.join("\n")
    );
    assert!(
        count_mismatches.is_empty(),
        "Account-picking / recovery-policy / boundary pattern counts drifted from `AUDITED_SITES`:\n{}",
        count_mismatches.join("\n")
    );
}
