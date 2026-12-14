// Which pull requests run the hosted macOS checks themselves (#1598).
//
// The merge queue runs every macOS check a change selects, on the commit it then
// puts on main, so nothing reaches main unchecked. On pull requests the same
// checks took 70% of the account's few macOS runners and found a defect in 2 of
// 139 runs. A pull request therefore leaves them to the queue unless it touches
// what only a Mac can check, or somebody asks for them.
import { openPullRequestLabels, repositoryHasLabel } from "./github-labels.mjs";

/** On a pull request: run its macOS checks here as well. */
export const MACOS_LABEL = "ci: macos";
/** On the repository: every pull request runs them, as before (docs/maintainers/ci-switches.md). */
export const MACOS_EVERYWHERE_LABEL = "ci: macos on every pull request";

// The Rust files that are, or contain, a module which exists only in a macOS
// build, among what selects the macOS checks. A test reads the module
// declarations and holds this list to them.
export const MACOS_MODULE_FILES = Object.freeze([
  "crates/dure-app/control-plane/tests/support/native_process_sample.rs",
  "crates/dure-app/control-plane/tests/support/process_cpu_contract.rs",
  "crates/dure-app/presence/src/macos.rs",
  "hmux/crates/hmux-client/src/legacy_terminate/platform.rs",
  "src-tauri/src/accounts.rs",
  "src-tauri/src/app_bundle_location.rs",
  "src-tauri/src/clipboard_image.rs",
  "src-tauri/src/feedback_capture.rs",
  "src-tauri/src/macos_dev_bundle.rs",
  "src-tauri/src/macos_notification_bridge.rs",
  "src-tauri/src/macos_notification_center.rs",
  "src-tauri/src/quit_confirmation.rs",
  "src-tauri/src/quit_request.rs",
  "src-tauri/src/remote_hmux_install/macos_ssh_smoke.rs",
  "src-tauri/src/share.rs",
  "src-tauri/src/shell_corner.rs",
  "src-tauri/src/team/keystore.rs",
  "src-tauri/src/traffic_lights.rs",
  "src-tauri/src/window_resize.rs",
]);

// What signs, notarizes or verifies the macOS app. A test holds this list to the
// scripts that call those tools.
export const MACOS_SIGNING_PATHS = Object.freeze([
  "scripts/bundle-release-dmg.mjs",
  "scripts/check-macos-signing.mjs",
  "scripts/entitle-macos-release.mjs",
  "scripts/install-macos.sh",
  "scripts/lib/macos-distribution-verification.mjs",
  "scripts/lib/macos-executable-signing.mjs",
  "scripts/lib/macos-keychain-probe.mjs",
  "scripts/lib/macos-notarization.mjs",
  "scripts/lib/macos-signing-readiness.mjs",
  "scripts/manage-hosted-signing-keychain.sh",
  "scripts/stage-hmux-runtime.sh",
  "src-tauri/tauri.macos.conf.json",
]);

const MAC_ONLY_PATTERNS = Object.freeze([
  // Native sources and the app's entitlements. No macOS check builds the iOS app.
  /^(?!mobile\/).*\.(?:c|entitlements|h|m|metal|mm|plist|swift|xib)$/,
  /^\.github\/workflows\/release(?:-[^/]+)?\.yml$/,
  /^scripts\/(?:lib\/)?release-[^/]+(?<!\.test\.mjs)$/,
  // The pinned Ghostty core and what builds and checks it.
  /^hmux\/crates\/terminal-core-ghostty\//,
  /^scripts\/ensure-ghostty-vt-proof\.mjs$/,
]);
const MAC_ONLY_PATHS = new Set([...MACOS_MODULE_FILES, ...MACOS_SIGNING_PATHS]);

/** Whether a pull request that changes this path runs its macOS checks itself. */
export function onlyMacCanCheck(path) {
  return MAC_ONLY_PATHS.has(path) || MAC_ONLY_PATTERNS.some((pattern) => pattern.test(path));
}

/**
 * How to get what the label asks for on a pull request, as the end of a sentence
 * that starts "To run them on this pull request, ". `workflow` is the file of the
 * run that says it. A fork's author can neither set a label here nor start a run
 * on a branch here, so they ask a maintainer. Runs read the label when they
 * start: a label set later counts for the next push or a rerun of all jobs, not
 * for a rerun of the failed ones.
 */
export function howToAskForMacosChecks({ fromFork, workflow }) {
  return fromFork
    ? `ask a maintainer in a comment: they set the label \`${MACOS_LABEL}\`, then re-run all jobs of this run`
    : `set the label \`${MACOS_LABEL}\`, then push again or re-run all jobs of this run, ` +
        `or run \`gh workflow run ${workflow} --ref <branch>\``;
}

/**
 * Why somebody asked for the macOS checks on this pull request, or null. A label
 * that can't be read counts as asked: that costs a runner and skips nothing.
 */
export function macosRequest({ api, repository, pullRequest }) {
  try {
    const labels = openPullRequestLabels({ api, repository, pullRequest }).map((name) => name.toLowerCase());
    if (labels.includes(MACOS_LABEL)) return `it has the label "${MACOS_LABEL}"`;
    if (repositoryHasLabel({ api, repository, name: MACOS_EVERYWHERE_LABEL })) {
      return `the repository has the label "${MACOS_EVERYWHERE_LABEL}"`;
    }
    return null;
  } catch (error) {
    return `its labels could not be read (${String(error?.stderr || error?.message || error).trim().split("\n")[0]})`;
  }
}
