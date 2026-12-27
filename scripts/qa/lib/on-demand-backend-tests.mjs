// The on-demand tests of the backend's libraries, of Claude's driver in the
// control plane's `tests/` folder and of the SSH route: those `cargo test`
// leaves out, marked `#[ignore]`. The rest of the control plane's folder isn't
// among them: Dure's browser and the Team host's long tests. The nightly run of
// main runs all of them (#4006), so a new one is covered the day it is written.
// Only what needs something that run hasn't, or measures instead of testing, is
// named here, by the test's full name, with the reason.
export const LIBRARIES = Object.freeze(["dure-control-plane", "dure-session-runtime", "dure-backend-client"]);
export const TEST_FILES = Object.freeze(["claude_*", "ssh_route"]);
// The tests of the control plane's library with these words in their names run
// against a provider's own program and a stand-in model, which the script beside
// them brings.
export const PROVIDER_TESTS = Object.freeze({
  live_opencode_: "scripts/qa/opencode-provider-conformance.mjs",
  live_pi_: "scripts/qa/pi-provider-conformance.mjs",
});

const BROWSER = "Dure's browser runs only on a Mac with Apple silicon";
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
  "a_connection_that_is_up_needs_nothing_in_its_folder": HELPER,
  "a_folder_goes_while_its_connection_still_waits": HELPER,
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
 * All that are `listed` but the ones named in `left` and those of
 * `controlPlane`, its library's own list, that a script of `providers` runs. A
 * name in `left` that is no longer a test, words in `providers` that no test
 * has, or no test at all, is an error, so that none can pass for a run.
 */
export function selectOnDemandTests(listed, controlPlane, left = NOT_IN_THE_NIGHTLY, providers = PROVIDER_TESTS) {
  // An exception names no test program, so it must not hide a second one's test.
  const twice = listed.filter((name, at) => listed.indexOf(name) !== at);
  if (twice.length > 0) throw new Error(`two test programs have an on-demand test of the same name:\n${twice.join("\n")}`);
  const words = Object.keys(providers);
  const gone = [
    ...Object.keys(left).filter((name) => !listed.includes(name)),
    ...words.filter((part) => !controlPlane.some((name) => name.includes(part))),
  ];
  if (gone.length > 0) {
    throw new Error(`scripts/qa/lib/on-demand-backend-tests.mjs names on-demand tests that don't exist:\n${gone.join("\n")}`);
  }
  const ofProviders = controlPlane.filter((name) => words.some((part) => name.includes(part)));
  const selected = listed.filter((name) => !Object.hasOwn(left, name) && !ofProviders.includes(name));
  if (selected.length === 0) throw new Error("there is no on-demand test to run");
  return selected;
}
