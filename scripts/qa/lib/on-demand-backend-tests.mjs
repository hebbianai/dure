// The on-demand tests of the backend's libraries, and of Claude's driver in the
// control plane's `tests/` folder: those `cargo test` leaves out, marked
// `#[ignore]`. The rest of that folder isn't among them: Dure's browser and the
// Team host's long tests. The nightly run of main runs all of them (#4006), so a
// new one is covered the day it is written. Only what needs something that run
// hasn't, or measures instead of testing, is named here, by the test's full name,
// with the reason.
export const LIBRARIES = Object.freeze(["dure-control-plane", "dure-session-runtime"]);
export const TEST_FILES = "claude_*";

const BROWSER = "Dure's browser runs only on a Mac with Apple silicon";
const OPENCODE = "needs a pinned OpenCode and a stand-in model: pnpm test:hmux-opencode";
const PI = "needs a pinned Pi and a stand-in model: pnpm test:hmux-pi";
const ACCOUNT = "needs a signed-in provider account";
const FOOTPRINT = "measures memory: scripts/qa/claude-sdk-driver-footprint-smoke.sh";
const HELPER = "a program that another test starts";

export const NOT_IN_THE_NIGHTLY = Object.freeze({
  "browser_service::construction_tests::deletion::canceled_profile_delete_retains_pending_native_owner_and_resumes_after_exit": BROWSER,
  "browser_service::construction_tests::failed_initial_browser_cleanup_remains_reachable_for_service_close_retry": BROWSER,
  "browser_service::construction_tests::init_scripts::launch_init_scripts_execute_before_first_navigation_in_owned_and_shared_initialization": BROWSER,
  "browser_service::construction_tests::initial_browser_construction_is_listed_and_closeable_before_startup_finishes": BROWSER,
  "browser_service::construction_tests::personal::personal_browser_opens_a_url_without_selecting_an_agent_workspace": BROWSER,
  "browser_service::construction_tests::profiles::concurrent_default_creates_share_pending_owner_and_close_waiters_before_startup": BROWSER,
  "browser_service::construction_tests::recovery::recovery_reclaims_closed_failed_create_slots_before_reopening_profile": BROWSER,
  "browser_service::installation::tests::fresh_home_download_install_and_browser_creation": BROWSER,
  "managed_structured_runtime::opencode_tests::live_opencode_keeps_the_exact_conversation_across_settings_and_reconnect": OPENCODE,
  "managed_structured_runtime::opencode_tests::live_opencode_opens_a_long_terminal_conversation_in_chat": OPENCODE,
  "managed_structured_runtime::opencode_tests::live_opencode_reads_a_large_file_in_the_terminal_and_in_chat": OPENCODE,
  "managed_structured_runtime::opencode_tests::live_opencode_tells_only_a_turn_it_gave_up_on_as_a_failure": OPENCODE,
  "opencode_session_client::tests::live_opencode_exact_session_settings_and_reconnect": "needs an OpenCode server with a stand-in model; no script runs it",
  "provider_model_catalog::tests::live_opencode_catalog": "needs an OpenCode with a stand-in model; no script runs it",
  "managed_structured_runtime::pi_tests::live_pi_opens_a_long_terminal_conversation_in_chat": PI,
  "managed_structured_runtime::pi_tests::live_pi_opens_a_terminal_conversation_with_shell_commands_in_chat": PI,
  "managed_structured_runtime::pi_tests::live_pi_preserves_conversation_across_settings_busy_turns_and_reconnect": PI,
  "managed_structured_runtime::pi_tests::live_pi_tells_only_a_turn_it_gave_up_on_as_a_failure": PI,
  "managed_structured_runtime::tests::goal_conversation_smoke::real_codex_continues_and_completes_an_explicit_goal": ACCOUNT,
  "provider_model_catalog::tests::live_provider_catalogs": ACCOUNT,
  "workflow_tests::claude_goal_smoke::real_claude_continues_and_completes_an_explicit_goal": ACCOUNT,
  "managed_structured_runtime::tests::initialized_codex_runtime_matrix_1_5_20_reattaches_backend_and_cleans_exactly":
    "measures capacity: scripts/qa/structured-chat-runtime-scale-smoke.sh",
  "workflow_tests::dispatch_stop_tests::shell_checkout_tests::process_fixture::create_child": HELPER,
  "initialized_claude_runtime_matrix_1_5_20_replaces_backend_and_cleans_exactly":
    "measures capacity: scripts/qa/structured-chat-runtime-scale-smoke.sh",
  "claude_sdk_driver_footprint_matrix_1_5_20_preserves_exact_hmux_ownership": FOOTPRINT,
  "shared_claude_sdk_host_with_hmux_native_relays_measures_1_5_20": FOOTPRINT,
  "claude_sdk_native_relay_fixture": HELPER,
  "shared_host_owner_process_fixture": HELPER,
  "workflow_tests::spawn_host_check_tests::live_codex_sandbox": "needs an installed Codex and the answer expected of its sandbox",
});

/** The test names in what `--ignored --list --format terse` prints. */
export function listedTests(output) {
  return output
    .split(/\r?\n/u)
    .filter((line) => line.endsWith(": test"))
    .map((line) => line.slice(0, -": test".length));
}

/**
 * All that are listed but the ones named in `left`. A name in `left` that is
 * no longer a test, or no test at all, is an error, so that neither can pass
 * for a run.
 */
export function selectOnDemandTests(listed, left = NOT_IN_THE_NIGHTLY) {
  // An exception names no test program, so it must not hide a second one's test.
  const twice = listed.filter((name, at) => listed.indexOf(name) !== at);
  if (twice.length > 0) throw new Error(`two test programs have an on-demand test of the same name:\n${twice.join("\n")}`);
  const gone = Object.keys(left).filter((name) => !listed.includes(name));
  if (gone.length > 0) {
    throw new Error(`scripts/qa/lib/on-demand-backend-tests.mjs names on-demand tests that don't exist:\n${gone.join("\n")}`);
  }
  const selected = listed.filter((name) => !Object.hasOwn(left, name));
  if (selected.length === 0) throw new Error("there is no on-demand test to run");
  return selected;
}
