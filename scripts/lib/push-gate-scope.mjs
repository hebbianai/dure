// Exact pushed paths -> the union of code gates that consume those paths.
//
// Keep this module deterministic and side-effect free. `pnpm gate:scope` and CI
// import it, while their respective callers remain responsible for executing
// Git. Unknown or shared inputs expand to every scope (fail closed);
// documentation and tracker metadata have no code-gate scope.

import { isHmuxTestOnlyPath } from "./hmux-test-only-path.mjs";
import { packageManifestScriptImpactPaths } from "./package-manifest-script-impact.mjs";
import { isScriptTestOpaqueResourcePath } from "./script-test-graph-paths.mjs";

export const PUSH_GATE_SCOPES = Object.freeze([
  "app-core",
  "design-coverage",
  "desktop",
  "feedback",
  "frontend",
  "hmux-core",
  "hmux-mobile-compat",
  "hub-client",
  "hub-protocol",
  "mobile-rust",
  "mobile-web",
  "process",
  "qa-tooling",
  "relay",
  "sampler",
  "script-tests",
  "team-qa",
  "terminal-state-protocol",
  "tooling",
]);

const FULL_SCOPE_SET = PUSH_GATE_SCOPES;

const DOCUMENT_PREFIXES = ["docs/", "hmux/docs/"];
const DOCUMENT_EXTENSION = /\.(?:jsonl|md|mdx|txt)$/;
const PUBLIC_DOCUMENT_PREFIXES = ["docs/public/"];
// Internal Marketing Labs records are intentionally outside docs/ so they can
// never enter the reviewed public publication tree by directory copy. Only
// Markdown is documentation-only: future executables, machine data, media, or
// unknown artifacts under this lab remain fail-closed.
const MARKETING_LAB_PREFIX = "marketing-labs/";
const MARKETING_LAB_DOCUMENT_EXTENSION = /\.md$/;

// Generated product media is documentation output and selects no code gate.
// Its executable capture tooling has a dedicated gate below; other tools/
// paths remain unknown/shared inputs and therefore fail closed.
const NON_PRODUCT_MEDIA_PREFIXES = ["docs/readme/media/"];

const FRONTEND_PREFIXES = ["public/", "src/"];
// The checked-in Rust protocol is a direct dependency of the shipped Hmux
// clients, desktop adapter, and mobile SSH carrier. The TypeScript projection
// is consumed by the frontend. Generator/tests remain a deterministic leaf:
// their gate rejects drift before any generated product file can change alone.
const TERMINAL_STATE_PROTOCOL_FRONTEND_PATHS = new Set([
  "src/contracts/terminalStateProtocol.ts",
]);
const TERMINAL_STATE_PROTOCOL_FRONTEND_PREFIXES = [
  "src/contracts/generated/terminalState/",
  "src/lib/terminal/state/",
];
const TERMINAL_STATE_PROTOCOL_RUST_PATHS = new Set([
  "hmux/crates/terminal-state-protocol/Cargo.toml",
]);
const TERMINAL_STATE_PROTOCOL_RUST_PREFIXES = [
  "hmux/crates/terminal-state-protocol/schema/",
  "hmux/crates/terminal-state-protocol/src/",
];
// The protocol's recorded frames, which the phone's terminal width test
// compiles in as well.
const TERMINAL_STATE_PROTOCOL_FIXTURE_PREFIX =
  "hmux/crates/terminal-state-protocol/fixtures/";
const TERMINAL_STATE_PROTOCOL_TOOLING_PREFIXES = [
  "hmux/crates/terminal-state-protocol/",
  "hmux/xtask/terminal-state-protocol-codegen/",
];

const TOOLING_PREFIXES = ["tools/media-capture/"];
const TOOLING_PATHS = new Set(["scripts/media-capture-contract.test.mjs"]);
const TOOLING_FRONTEND_CONSUMER_PATHS = new Set([
  "src/lib/qa/qaHarnessGlobals.ts",
  "src/qa.ts",
]);
const QA_TOOLING_PREFIXES = ["scripts/qa/", "src/qa/"];
// Files outside crates/dure-app that its tests compile in.
const APP_CORE_TEST_FIXTURES_IN_QA = new Set([
  "scripts/qa/fixtures/claude-background-work.json",
]);
const APP_CORE_TEST_SOURCES_IN_DESKTOP = new Set([
  "src-tauri/src/dure_backend_transport/operations.json",
  "src-tauri/src/managed_hook_rendering.rs",
]);
// CI builds and runs the app core's tests through these.
const APP_CORE_TEST_RUNNER_PATHS = new Set([
  "scripts/app-core-tests.mjs",
  "scripts/lib/cargo-tests.mjs",
  "scripts/lib/control-plane-tests.mjs",
]);
// The desktop ships this hook, and the tests of the Hmux runtime and of the
// app core run it.
const MANAGED_CLAUDE_HOOK_PATH = "src-tauri/resources/managed-claude-hook.py";
const QA_TOOLING_PATHS = new Set([
  "src/lib/qa/qaHarnessGlobals.ts",
  "src/qa.ts",
]);
const CLI_SCRIPT_PATHS = new Set(["cli/dure.mjs"]);
const CLI_SCRIPT_PREFIXES = ["cli/lib/"];
const PROMPT_WORDS = "cli/lib/first-prompt-words.json";
const PROMPT_FORMATTER = "hmux/crates/hmux-cli/src/first_prompt_words.rs";
// The CLI command that Hmux's tests run against the real `hmux`: its module and
// everything that imports. push-gate-scope.test.mjs holds the list to both.
const HMUX_TESTED_CLI_PATHS = new Set([
  "cli/lib/bounded-command.mjs",
  "cli/lib/managed-rehost-identity.mjs",
  "cli/lib/managed-rehost-status.mjs",
  "cli/lib/process-interrupt.mjs",
  "cli/lib/program-launch.mjs",
]);
const PUSH_SERVICE_PREFIX = "mobile/push-service/";
const BACKEND_CLIENT_VECTORS_PREFIX = "crates/dure-app/backend-client/testdata/";

// Hmux's, the process crates' and the desktop app's tests compile this in too,
// to write the programs they run.
const FIXTURE_EXECUTABLE_PATH = "crates/dure-app/control-plane/src/fixture_executable.rs";
const SCRIPT_TEST_PREFIX = "scripts/";
const SCRIPT_NATIVE_PREFIX = "scripts/native/";
const SCRIPT_TEST_SUFFIX = ".test.mjs";
const SCRIPT_MODULE_SUFFIXES = [".mjs", ".js"];
// The deploy executor consumes this manifest as source for its staged script
// closure. Its behavioral and content-address contracts live in script tests.
// The public docs site config is read by the download delivery script test,
// so it is a test input although it lives in the documentation tree.
const SCRIPT_TEST_RESOURCE_PATHS = new Set([
  "docs/public/docs.json",
  "scripts/dev-deploy-executor-files.json",
]);
const FRONTEND_ARCHITECTURE_PATHS = new Set([
  "scripts/architecture-fitness-baseline.json",
]);
// This generated surface is produced and conformance-checked by dure-app,
// imported by the frontend, and compiled through the src-tauri dure-app
// dependency. Keep unknown generated contracts fail-closed below instead of
// granting the whole directory this bounded consumer set.
const DURE_APP_GENERATED_CONTRACT_PATHS = new Set([
  "src/contracts/generated/extensionContracts.ts",
]);
// What an error report may name: the frontend's types come from it, and the
// desktop compiles it in to check a report before it saves one.
const ERROR_REPORT_VALUES_PATH = "src/lib/platform/errorReportValues.json";
// The control-plane capability manifest: read by the CLI promotion/contract
// modules (script-tests) and compiled into the Rust control plane (app-core,
// desktop, frontend). hmux never reads it.
const CONTROL_PLANE_BUILD_IDENTITY_PATH =
  "cli/lib/control-plane-build-identity.json";
const RUNTIME_FREE_SCOPES = new Set([
  "design-coverage",
  "frontend",
  "mobile-web",
  "qa-tooling",
  "script-tests",
  "tooling",
]);
const ROOT_NODE_DEPENDENCY_SCOPES = new Set([
  "design-coverage",
  "desktop",
  "frontend",
  "qa-tooling",
  "script-tests",
  "terminal-state-protocol",
  "tooling",
]);

// Design checks consume source inventory, optional mockups and token contracts.
// Unknown design/ inputs stay fail-closed; DESIGN.md remains a checked token input.
const DESIGN_COVERAGE_PREFIXES = [
  "design/engine/",
  "design/glass-mockups/",
  "design/mockups/",
];
const DESIGN_COVERAGE_PATHS = new Set([
  "DESIGN.md",
  "design/CLAUDE.mobile.md",
  "design/GLASS.md",
  "design/SOUL.md",
  "design/SOUL.web.md",
  "design/WRITING.md",
  "design/design-coverage-baseline.json",
  "design/inventory.overrides.yaml",
  "design/raw-color-allowlist.json",
]);
// Declared scan roots / token sources: pushes that move the denominator run
// the design checks alongside their product gate. Adding a scan
// root or token source must extend this list in the same change.
// src/lib/theme/oklch.ts is here because the engine's colour contract asserts
// numeric parity against it; a push that changes it must run the gate that
// would break. push-gate-scope.test.mjs derives the engine's src import
// closure and fails when a new one is missing from this list.
const DESIGN_DENOMINATOR_PREFIXES = ["src/components/"];
const DESIGN_DENOMINATOR_PATHS = new Set([
  "src/index.css",
  "src/lib/theme/oklch.ts",
  "src/lib/theme/themeStyle.ts",
]);

const SHARED_OR_GATE_PREFIXES = [
  ".cargo/",
  ".github/",
  "src/contracts/generated/",
];

// These modules decide what evidence is sufficient. They must prove a full
// gate after changing their own authority, even though ordinary tested Node
// tooling below uses the runtime-free script-tests scope.
const VERIFICATION_AUTHORITY_PATHS = new Set([
  // It reads which long jobs a pull request's run passed, which a merge queue
  // entry then leaves out (public-ci.mjs).
  "scripts/lib/ci-queue-wait.mjs",
  // It names the keys of the caches the Hmux and desktop jobs restore.
  "scripts/lib/main-caches.mjs",
  "scripts/lib/main-merge-queue.mjs",
  "scripts/lib/package-manifest-script-impact.mjs",
  "scripts/lib/push-gate-contract.mjs",
  "scripts/lib/push-gate-scope.mjs",
  "scripts/lib/script-test-graph-paths.mjs",
  "scripts/lib/script-test-projects.mjs",
  "scripts/node-dependency-preflight.mjs",
  "scripts/public-ci.mjs",
  "scripts/run-changed-script-tests.mjs",
  "scripts/run-push-gates.mjs",
]);

// The public workflow and the workflows it calls run the checks the modules
// above choose.
const CHECK_WORKFLOW_PATHS = new Set([
  ".github/workflows/dependency-advisories.yml",
  ".github/workflows/hosted-macos-turn.yml",
  ".github/workflows/public-repository.yml",
]);

/**
 * Whether a change to `path` changes which checks run or what they accept. A
 * Beta built on such a change waits for main's run of every suite instead of
 * the merge queue's check, which that change judged itself (#2866).
 */
export function decidesChecks(path) {
  return VERIFICATION_AUTHORITY_PATHS.has(path) || CHECK_WORKFLOW_PATHS.has(path);
}

const ROOT_DOCUMENTS = new Set([
  "CLAUDE.md",
  "README.ko.md",
  "README.md",
  "README.zh.md",
]);

// A repository-root markdown file is documentation. Markdown that product code
// compiles in (cli/skills/**, plugins/**) lives in a subdirectory and stays
// fail-closed below, and DESIGN.md is classified as a coverage input before
// this rule is reached. Without it, adding a stray root note selected every
// gate, which made the cheapest possible change the most expensive to land.
const ROOT_DOCUMENT_EXTENSION = /^[^/]+\.(?:md|mdx|txt)$/;

const ROOT_SHARED_INPUTS = new Set([
  "biome.json",
  "components.json",
  "package.json",
  "pnpm-lock.yaml",
  "tsconfig.json",
  "tsconfig.node.json",
  "vite.config.ts",
  "vitest.config.ts",
]);

// Hmux links these crates/dure-app crates by path (`hmux mobile-gateway`, the
// runtime's state-report broker and the session starter), so a change there can
// break the Hmux workspace without touching a file inside it.
const HMUX_LINKED_DURE_APP_PREFIXES = [
  "crates/dure-app/code-signature/",
  "crates/dure-app/hub-conversation/",
  "crates/dure-app/private-files/",
  "crates/dure-app/provider-hooks/",
  "crates/dure-app/provider-transcript/",
  "crates/dure-app/source-control/",
];

// The control plane, session runtime and phone hub in crates/dure-app link
// these Hmux crates by path, directly or through one another, so their changes
// also need the app core gate. hmux/protocol/ is compiled into
// hmux-runtime-contract.
const DURE_APP_HMUX_PREFIXES = [
  "hmux/crates/hmux-client/",
  "hmux/crates/hmux-host/",
  "hmux/crates/hmux-local-platform/",
  "hmux/crates/hmux-runtime-contract/",
  "hmux/crates/hmux-session-protocol/",
  "hmux/crates/hmux-ssh-transport/",
  "hmux/protocol/",
];
// The desktop and the phone link the same ones.
const HMUX_DESKTOP_AND_MOBILE_PREFIXES = DURE_APP_HMUX_PREFIXES;
// On macOS, both hmux-runtime and dure-control-plane link the session starter
// client, while mobile never links it (#4060).
const HMUX_SESSION_STARTER_PREFIX = "hmux/crates/hmux-session-starter/";

// The crate `pnpm hmux:mobile` lints with `--all-targets`.
const HMUX_MOBILE_LINTED_CRATE_PREFIX = "hmux/crates/hmux-client/";
// Its tests run on Windows beside the desktop's compile check
// (`pnpm private:windows`), with the changes the desktop's scope selects.
const HMUX_WINDOWS_TESTED_CRATE_PREFIX = "hmux/crates/hmux-local-platform/";

// The phone's pairing tests start the real `hmux pair start`, built from this
// workspace, and hold the bytes it exchanges to the phone's own.
const HMUX_PAIRING_HOST_PREFIX = "hmux/crates/hmux-cli/src/pairing/";

const HMUX_LOCAL_RUNTIME_ONLY_PATHS = new Set([
  "hmux/crates/hmux-client/src/legacy_terminate.rs",
  "hmux/crates/hmux-client/src/managed_attach.rs",
  "hmux/crates/hmux-client/src/managed_authorization.rs",
  "hmux/crates/hmux-client/src/managed_create.rs",
  "hmux/crates/hmux-client/src/managed_stop.rs",
  "hmux/crates/hmux-client/src/runtime_broker.rs",
  "hmux/crates/hmux-client/src/standalone_create.rs",
  "hmux/crates/hmux-client/src/state_gc.rs",
  "hmux/crates/hmux-host/src/session_host.rs",
]);

const HMUX_LOCAL_RUNTIME_ONLY_PREFIXES = [
  "hmux/crates/hmux-client/src/legacy_terminate/",
  "hmux/crates/hmux-client/src/transport/unix_socket.rs",
  "hmux/crates/hmux-host/src/terminal_replay/",
];

function isHmuxLocalRuntimeOnlyPath(path) {
  return (
    HMUX_LOCAL_RUNTIME_ONLY_PATHS.has(path) ||
    HMUX_LOCAL_RUNTIME_ONLY_PREFIXES.some((prefix) => path.startsWith(prefix))
  );
}

function canonicalScopeSet(scopes) {
  const selected = new Set(scopes);
  return PUSH_GATE_SCOPES.filter((scope) => selected.has(scope));
}

function fullScopeSet() {
  return [...FULL_SCOPE_SET];
}

function isEmptyScopePath(path) {
  if (
    path.startsWith(MARKETING_LAB_PREFIX) &&
    MARKETING_LAB_DOCUMENT_EXTENSION.test(path)
  ) {
    return true;
  }
  if (PUBLIC_DOCUMENT_PREFIXES.some((prefix) => path.startsWith(prefix))) {
    return true;
  }
  if (NON_PRODUCT_MEDIA_PREFIXES.some((prefix) => path.startsWith(prefix))) {
    return true;
  }
  if (path === ".beads") return true;
  if (path.startsWith(".beads/")) return true;
  if (path === "AGENTS.md" || path.endsWith("/AGENTS.md")) return true;
  if (ROOT_DOCUMENTS.has(path)) return true;
  if (
    DOCUMENT_PREFIXES.some((prefix) => path.startsWith(prefix)) &&
    DOCUMENT_EXTENSION.test(path)
  ) {
    return true;
  }
  return (
    path === "hmux/LICENSE" ||
    path === "hmux/README.md" ||
    path === "hmux/SOURCE_PROVENANCE.md" ||
    path === "cli/README.md" ||
    path === "mobile/README.md"
  );
}

function scopesForKnownPath(path) {
  if (SCRIPT_TEST_RESOURCE_PATHS.has(path)) return ["script-tests"];
  if (isEmptyScopePath(path)) return [];
  if (path.startsWith(MARKETING_LAB_PREFIX)) return null;
  if (DOCUMENT_PREFIXES.some((prefix) => path.startsWith(prefix))) return null;

  if (VERIFICATION_AUTHORITY_PATHS.has(path)) return fullScopeSet();

  if (
    TERMINAL_STATE_PROTOCOL_RUST_PATHS.has(path) ||
    TERMINAL_STATE_PROTOCOL_RUST_PREFIXES.some((prefix) =>
      path.startsWith(prefix),
    )
  ) {
    return [
      "app-core",
      "terminal-state-protocol",
      "hmux-core",
      "hmux-mobile-compat",
      "desktop",
      "mobile-rust",
    ];
  }
  if (
    TERMINAL_STATE_PROTOCOL_FRONTEND_PATHS.has(path) ||
    TERMINAL_STATE_PROTOCOL_FRONTEND_PREFIXES.some((prefix) =>
      path.startsWith(prefix),
    )
  ) {
    return ["terminal-state-protocol", "frontend"];
  }
  if (path.startsWith(TERMINAL_STATE_PROTOCOL_FIXTURE_PREFIX)) {
    return ["mobile-rust", "terminal-state-protocol"];
  }
  if (
    TERMINAL_STATE_PROTOCOL_TOOLING_PREFIXES.some((prefix) =>
      path.startsWith(prefix),
    )
  ) {
    return ["terminal-state-protocol"];
  }

  if (
    DESIGN_COVERAGE_PATHS.has(path) ||
    DESIGN_COVERAGE_PREFIXES.some((prefix) => path.startsWith(prefix))
  ) {
    return ["design-coverage"];
  }
  // Any other design/ path is an unknown input to the coverage judgment.
  if (path.startsWith("design/")) return null;

  if (TOOLING_PATHS.has(path)) return ["tooling"];
  if (TOOLING_PREFIXES.some((prefix) => path.startsWith(prefix))) {
    return ["tooling"];
  }
  if (TOOLING_FRONTEND_CONSUMER_PATHS.has(path)) {
    return ["qa-tooling", "tooling"];
  }
  if (
    path.startsWith(SCRIPT_TEST_PREFIX) &&
    path.endsWith(SCRIPT_TEST_SUFFIX)
  ) {
    return ["script-tests"];
  }
  if (QA_TOOLING_PATHS.has(path)) return ["qa-tooling"];
  if (APP_CORE_TEST_FIXTURES_IN_QA.has(path)) return ["app-core", "qa-tooling"];
  if (QA_TOOLING_PREFIXES.some((prefix) => path.startsWith(prefix))) {
    return isScriptTestOpaqueResourcePath(path)
      ? ["qa-tooling", "script-tests"]
      : ["qa-tooling"];
  }
  if (
    path.startsWith(SCRIPT_NATIVE_PREFIX) &&
    isScriptTestOpaqueResourcePath(path)
  ) {
    return ["script-tests"];
  }
  if (FRONTEND_ARCHITECTURE_PATHS.has(path)) return ["frontend"];
  if (DURE_APP_GENERATED_CONTRACT_PATHS.has(path)) {
    return ["app-core", "desktop", "frontend"];
  }
  if (path === ERROR_REPORT_VALUES_PATH) return ["desktop", "frontend"];
  if (path === PROMPT_WORDS) return ["app-core", "hmux-core", "script-tests"];
  if (path === CONTROL_PLANE_BUILD_IDENTITY_PATH) {
    return ["app-core", "desktop", "frontend", "script-tests"];
  }
  if (
    (CLI_SCRIPT_PATHS.has(path) ||
      CLI_SCRIPT_PREFIXES.some((prefix) => path.startsWith(prefix))) &&
    SCRIPT_MODULE_SUFFIXES.some((suffix) => path.endsWith(suffix))
  ) {
    if (path.endsWith(SCRIPT_TEST_SUFFIX)) return ["script-tests"];
    // The control plane's tests start the CLI and load its contract modules.
    return HMUX_TESTED_CLI_PATHS.has(path)
      ? ["app-core", "hmux-core", "script-tests"]
      : ["app-core", "script-tests"];
  }
  if (APP_CORE_TEST_RUNNER_PATHS.has(path)) return ["app-core", "script-tests"];
  if (
    path.startsWith(SCRIPT_TEST_PREFIX) &&
    SCRIPT_MODULE_SUFFIXES.some((suffix) => path.endsWith(suffix))
  ) {
    return ["script-tests"];
  }

  if (
    ROOT_SHARED_INPUTS.has(path) ||
    SHARED_OR_GATE_PREFIXES.some((prefix) => path.startsWith(prefix))
  ) {
    return fullScopeSet();
  }

  if (
    DESIGN_DENOMINATOR_PATHS.has(path) ||
    DESIGN_DENOMINATOR_PREFIXES.some((prefix) => path.startsWith(prefix))
  ) {
    return ["design-coverage", "frontend"];
  }

  if (path === "index.html" || FRONTEND_PREFIXES.some((prefix) => path.startsWith(prefix))) {
    return ["frontend"];
  }

  // The CLI's SSH tests and Hmux's SSH route test read the backend client's vectors too.
  if (path.startsWith(BACKEND_CLIENT_VECTORS_PREFIX)) {
    return ["app-core", "desktop", "frontend", "hmux-core", "script-tests"];
  }
  if (path.startsWith("crates/dure-app/")) {
    const scopes = ["app-core", "desktop", "frontend"];
    if (HMUX_LINKED_DURE_APP_PREFIXES.some((prefix) => path.startsWith(prefix))) {
      scopes.push("hmux-core");
    }
    // The process crates' tests compile it in, and the phone links hmux-client,
    // which names the file and compiles it in the phone's own lint.
    if (path === FIXTURE_EXECUTABLE_PATH) scopes.push("hmux-core", "hmux-mobile-compat", "mobile-rust", "process", "sampler");
    return scopes;
  }
  // The sampler lists processes itself since #2235 and links it no more.
  if (path.startsWith("crates/hebbian-bounded-process/")) {
    return ["app-core", "desktop", "hmux-core", "process"];
  }
  // The sampler's executable table and the frontend provider catalog are
  // both held to this vector, so it gates the two tests that read it.
  if (path.startsWith("crates/hebbian-process-sampler/testdata/")) {
    return ["frontend", "sampler"];
  }
  // hmux-session-protocol re-exports the agent provider identity, so every
  // client of the Hmux protocol links it, the phone too.
  if (path.startsWith("crates/hebbian-process-sampler/agent-provider/")) {
    return ["app-core", "desktop", "hmux-core", "hmux-mobile-compat", "mobile-rust", "sampler"];
  }
  // The control plane reads the machine's process census with the sampler.
  if (path.startsWith("crates/hebbian-process-sampler/")) {
    return ["app-core", "desktop", "hmux-core", "sampler"];
  }
  // The phone and the hub both link this, and it is the only definition of the
  // bytes between them — so a change here has to gate both consumers, not just
  // its own tests: the hub (crates/dure-app/phone-hub), the desktop that
  // hosts it, the shared hub client, and the team scenarios that speak it from
  // both ends. `hmux mobile-gateway` answers the phone over SSH in the same
  // words, so Hmux links it too, although the crate depends on nothing there.
  if (path.startsWith("crates/dure-hub-protocol/")) {
    const scopes = [
      "app-core",
      "desktop",
      "hmux-core",
      "hub-client",
      "hub-protocol",
      "mobile-rust",
      "relay",
    ];
    // The CLI's notify test reads the notice rules' table too.
    if (path === "crates/dure-hub-protocol/testdata/notice-text-v1.json") {
      scopes.push("script-tests");
    }
    scopes.push("team-qa");
    return scopes;
  }
  // The desktop, phone and team scenarios link the hub client, and the phone
  // hub and the control plane take it as a *dev*-dependency, to test a team's
  // host with the client a member's app uses.
  if (path.startsWith("crates/dure-hub-client/")) {
    return ["app-core", "desktop", "hub-client", "mobile-rust", "team-qa"];
  }
  // QA only: no product links the team scenarios. The control plane and the
  // desktop take them as a *dev*-dependency: one runs them against the real
  // backend, the other has its app meet their scripted host.
  if (path.startsWith("crates/dure-team-qa/")) {
    return ["app-core", "desktop", "team-qa"];
  }
  // The relay is a separately deployed service and no shipped product code
  // links it. The phone hub, the hub client, the team scenarios and the
  // desktop's team end-to-end test do take it as a *dev*-dependency: they
  // dial a real relay in their tests rather than a stand-in, so a change here
  // can break any of those suites on its own.
  if (path.startsWith("crates/dure-relay/")) {
    return ["app-core", "desktop", "hub-client", "relay", "team-qa"];
  }
  // The feedback intake is a separately deployed service too, and unlike the
  // relay no crate takes it even as a dev-dependency — nothing in this
  // repository links it at all — so its own verification is the entire
  // consumer set. Without this branch it matched nothing and expanded to
  // every scope: fail-closed, but `feedback` was not among them, so the one
  // suite that covers this crate was in no gate's plan.
  if (path.startsWith("crates/dure-feedback-intake/")) {
    return ["feedback"];
  }

  if (APP_CORE_TEST_SOURCES_IN_DESKTOP.has(path)) return ["app-core", "desktop"];
  if (path === MANAGED_CLAUDE_HOOK_PATH) return ["app-core", "desktop", "hmux-core"];
  if (path.startsWith("src-tauri/")) return ["desktop"];

  if (path.startsWith("mobile/src-tauri/")) return ["mobile-rust"];
  // The native and WebView tests share notification tap fixtures.
  if (path.startsWith("mobile/testdata/")) return ["mobile-rust", "mobile-web"];
  // The service's Node suite runs with mobile tests. The phone hub, which the
  // desktop links, sends real signed requests through it in its own tests.
  if (path.startsWith(PUSH_SERVICE_PREFIX)) return ["app-core", "desktop", "mobile-web"];
  if (path.startsWith("mobile/")) return ["mobile-web"];

  if (path.startsWith("hmux/")) {
    const scopes = ["hmux-core"];
    if (isHmuxTestOnlyPath(path)) {
      // The phone's lint (`pnpm hmux:mobile`) compiles this one crate with its
      // tests, without the features of a computer: a test there that uses what
      // only a computer's build has breaks it (#3381, #3449).
      if (path.startsWith(HMUX_MOBILE_LINTED_CRATE_PREFIX)) scopes.push("hmux-mobile-compat");
      if (path.startsWith(HMUX_WINDOWS_TESTED_CRATE_PREFIX)) scopes.push("desktop");
      return scopes;
    }
    if (
      path === PROMPT_FORMATTER ||
      path.startsWith(HMUX_SESSION_STARTER_PREFIX) ||
      DURE_APP_HMUX_PREFIXES.some((prefix) => path.startsWith(prefix))
    ) {
      scopes.push("app-core");
    }
    if (path.startsWith(HMUX_PAIRING_HOST_PREFIX)) scopes.push("mobile-rust");
    if (isHmuxLocalRuntimeOnlyPath(path) || path.startsWith(HMUX_SESSION_STARTER_PREFIX)) {
      scopes.push("desktop");
    } else if (HMUX_DESKTOP_AND_MOBILE_PREFIXES.some((prefix) => path.startsWith(prefix))) {
      scopes.push("desktop", "hmux-mobile-compat", "mobile-rust");
    } else if (path === "hmux/Cargo.toml" || path === "hmux/Cargo.lock") {
      // The mobile negative build shares the Hmux workspace dependency graph.
      scopes.push("desktop", "hmux-mobile-compat", "mobile-rust");
      // Linked Hmux crates inherit workspace package settings from here.
      if (path === "hmux/Cargo.toml") scopes.push("app-core");
    }
    return scopes;
  }

  if (ROOT_DOCUMENT_EXTENSION.test(path)) return [];

  return null;
}

/**
 * Return a canonical, sorted union of code-gate scopes for changed Git paths.
 *
 * A null/invalid/unknown path is a classifier failure and therefore expands
 * to every scope. An empty path list is a valid empty diff and returns [].
 * Root manifest narrowing additionally requires a trusted before/after pair;
 * path-only callers retain the same fail-closed result as before.
 */
export function classifyChangedPaths(paths, evidence = {}) {
  if (!Array.isArray(paths)) return fullScopeSet();

  const scopes = new Set();
  for (const path of paths) {
    if (typeof path !== "string" || path.length === 0 || path.includes("\0")) {
      return fullScopeSet();
    }

    if (path === "package.json") {
      let packageManifest;
      try {
        packageManifest = evidence?.packageManifest;
      } catch {
        return fullScopeSet();
      }
      const commandPaths = packageManifestScriptImpactPaths(packageManifest);
      if (commandPaths === null) return fullScopeSet();
      for (const commandPath of commandPaths) {
        const commandScopes = scopesForKnownPath(commandPath);
        if (commandScopes === null || commandScopes.length === 0) {
          return fullScopeSet();
        }
        for (const scope of commandScopes) scopes.add(scope);
      }
      continue;
    }

    const pathScopes = scopesForKnownPath(path);
    if (pathScopes === null) return fullScopeSet();
    for (const scope of pathScopes) scopes.add(scope);
  }
  return canonicalScopeSet(scopes);
}

// What the tests of the three largest suites cover themselves: their own code, and
// the files elsewhere that they start, read or compile in.
const SUITE_OWNS = Object.freeze({
  "app-core": (path) =>
    path === PROMPT_FORMATTER ||
    path.startsWith("crates/dure-app/") ||
    // The bundled plugins' manifests, and what the `dure` CLI runs and reads.
    path.startsWith("plugins/") ||
    ((CLI_SCRIPT_PATHS.has(path) || CLI_SCRIPT_PREFIXES.some((prefix) => path.startsWith(prefix))) &&
      ![SCRIPT_TEST_SUFFIX, ".d.mts"].some((suffix) => path.endsWith(suffix))) ||
    // The phone hub is the other end of this protocol.
    path.startsWith("crates/dure-hub-protocol/") ||
    path.startsWith(PUSH_SERVICE_PREFIX) ||
    APP_CORE_TEST_RUNNER_PATHS.has(path) ||
    APP_CORE_TEST_FIXTURES_IN_QA.has(path) ||
    APP_CORE_TEST_SOURCES_IN_DESKTOP.has(path) ||
    path === MANAGED_CLAUDE_HOOK_PATH,
  // Nothing else builds the crate for Touch ID, links dictation's engine and
  // microphone, or tests the process sampler on macOS.
  desktop: (path) =>
    path === FIXTURE_EXECUTABLE_PATH ||
    path === ERROR_REPORT_VALUES_PATH ||
    [
      "src-tauri/",
      "plugins/",
      "crates/dure-app/presence/",
      "crates/dure-app/code-signature/",
      "crates/dure-app/dictation/",
      "crates/hebbian-process-sampler/",
    ].some((prefix) =>
      path.startsWith(prefix),
    ),
  "hmux-core": (path) =>
    path === PROMPT_WORDS ||
    path.startsWith("hmux/") ||
    path.startsWith(BACKEND_CLIENT_VECTORS_PREFIX) ||
    path === FIXTURE_EXECUTABLE_PATH ||
    path === MANAGED_CLAUDE_HOOK_PATH ||
    HMUX_TESTED_CLI_PATHS.has(path),
});

/**
 * Whether a suite's tests cover a path themselves. Any other path that selects the
 * suite reaches it through a crate it links or an input it shares.
 */
export function suiteOwnsPath(suite, path) {
  return !isEmptyScopePath(path) && SUITE_OWNS[suite](path);
}

const CORE_CODE = "crates/dure-app/(?:(?:control-plane|provider-runtime)/)?(?:src|tests)/";
const TEAM_CODE = "crates/dure-app/team/src/";
const CLI_CODE = "cli/lib/";
const HMUX_CLI_CODE = "hmux/crates/hmux-cli/src/";
const HMUX_CLIENT_CODE = "hmux/crates/hmux-client/src/";
const DESKTOP_CODE = "src-tauri/src/";
/** The ground where a mistake reaches people's data, other versions or their
 * machines, and a later fix can't take it back (#2866), by area. A merge queue entry
 * that changes a long part's own files there runs that part's whole tests again,
 * even when its pull request's own run passed them. Only the long parts' files are
 * listed: the queue runs every other part's tests anyway. Each entry is the start of
 * a path. */
export const SENSITIVE_GROUND = Object.freeze({
  "saved data and its steps": [
    "crates/dure-app/(?:sqlite|team-sqlite)/",
    `${CORE_CODE}(?:storage_|private_record|domain_store)`,
    `${CLI_CODE}(?:migrate-home|agent-registry-file)`,
    `${HMUX_CLIENT_CODE}recovery_journal/`,
    `${DESKTOP_CODE}(?:durable_writes|agent_registry|app_state_snapshot)`,
  ],
  "protocols between versions": [
    "crates/(?:dure-hub-protocol|dure-hub-client)/",
    "crates/dure-app/protocol/",
    `${TEAM_CODE}(?:wire|frame)`,
    `${CLI_CODE}contracts/`,
    "hmux/crates/(?:hmux-session-protocol|terminal-state-protocol|hmux-runtime-contract)/",
    `${CORE_CODE}(?:capability_wire|codex_app_server_protocol|compatibility|contract)`,
  ],
  "sign-in and accounts": [
    "crates/dure-app/provider-profile/",
    `${CLI_CODE}(?:account|login|recovery-accounts|registered-account|run-account|app-selected-account|spawn-credential)`,
    `${CORE_CODE}(?:provider_sign_in|provider_account|provider_credential|provider_login|listed_sign_ins)`,
    `${DESKTOP_CODE}(?:accounts|login_|remote_login|remote_accounts|conversation_account|session_credentials|secrets)`,
  ],
  "remote access and keys": [
    "crates/dure-app/(?:phone-hub|backend-client)/",
    `${TEAM_CODE}(?:identity|invite_link|admission|principal)`,
    `${CLI_CODE}(?:backend-ssh-|app-ssh-|ssh-)`,
    "hmux/crates/hmux-ssh-transport/",
    `${HMUX_CLI_CODE}(?:pairing|key_removal)`,
    `${HMUX_CLIENT_CODE}(?:managed_authorization|offline_pairing|online_pairing)`,
    `${CORE_CODE}(?:client_link|client_outbox|host_pass|phone_hub)`,
    `${DESKTOP_CODE}(?:ssh|remote_|mobile_pairing|hub/|server)`,
  ],
  "the updater": [
    `${CORE_CODE}(?:replacement|previous_backend|service_lifecycle|installation_identity|generation_lock|generation_socket|default_checkpoint)`,
    `${CLI_CODE}updater-signature`,
    `${HMUX_CLI_CODE}standalone_upgrade`,
    `${DESKTOP_CODE}(?:dure_backend_|dure_cli_install)`,
  ],
  "starting and stopping sessions": [
    "crates/dure-app/session-runtime/",
    "hmux/crates/(?:hmux-runtime|hmux-local-platform|hmux-session-starter)/",
    "hmux/crates/hmux-host/src/(?:session_host|local_transport|provider_epoch)",
    `${HMUX_CLIENT_CODE}(?:managed_stop|exited_retirement)`,
    `${CORE_CODE}(?:agent_spawn|agent_runtime_|agent_recovery|agent_dispatch_stop|managed_|macos_starter_|claude_structured_runtime|claude_sdk_host|codex_connection|structured_provider|owned_process)`,
    `${DESKTOP_CODE}(?:spawn|hmux|managed_)`,
  ],
});
const SENSITIVE = new RegExp(`^(?:${Object.values(SENSITIVE_GROUND).flat().join("|")})`);

/** Whether a path is on the sensitive ground (SENSITIVE_GROUND). */
export function onSensitiveGround(path) {
  return SENSITIVE.test(path);
}

/**
 * Whether a verified scope union needs Rust/Cargo runner setup.
 *
 * Invalid scope input fails closed. Hmux behavior smoke is a separate
 * capability and may independently require the heavy runtime.
 */
export function verificationScopesRequireHeavyRuntime(scopes) {
  if (!Array.isArray(scopes)) return true;
  return scopes.some(
    (scope) =>
      typeof scope !== "string" ||
      !PUSH_GATE_SCOPES.includes(scope) ||
      !RUNTIME_FREE_SCOPES.has(scope),
  );
}

/** Whether a scope union executes tools from the root node_modules install. */
export function verificationScopesRequireRootNodeDependencies(scopes) {
  if (!Array.isArray(scopes)) return true;
  return scopes.some(
    (scope) =>
      typeof scope !== "string" ||
      !PUSH_GATE_SCOPES.includes(scope) ||
      ROOT_NODE_DEPENDENCY_SCOPES.has(scope),
  );
}

/**
 * Arguments callers must use to obtain unquoted, NUL-delimited path bytes.
 *
 * --no-renames deliberately represents a rename as its deleted and added
 * endpoints, so scope classification sees both affected consumers.
 */
export function gitDiffNameOnlyArgs(base, head) {
  if (typeof base !== "string" || base.length === 0 || base.includes("\0")) {
    throw new TypeError("base revision must be a non-empty string");
  }
  if (typeof head !== "string" || head.length === 0 || head.includes("\0")) {
    throw new TypeError("head revision must be a non-empty string");
  }
  return ["diff", "--no-renames", "--name-only", "-z", `${base}..${head}`, "--"];
}

/**
 * Parse `git diff --name-only -z` output without interpreting newlines,
 * quotes, backslashes, or other legal filename characters as separators.
 */
export function parseNullDelimitedGitPaths(output) {
  if (!(typeof output === "string" || output instanceof Uint8Array)) {
    throw new TypeError("git diff output must be a string or byte array");
  }

  const bytes =
    typeof output === "string" ? new TextEncoder().encode(output) : new Uint8Array(output);
  if (bytes.length === 0) return [];
  if (bytes.at(-1) !== 0) throw new Error("git diff -z output is not NUL-terminated");

  const decoded = new TextDecoder("utf-8", { fatal: true }).decode(bytes.subarray(0, -1));
  const paths = decoded.split("\0");
  if (paths.some((path) => path.length === 0)) {
    throw new Error("git diff -z output contains an empty path");
  }
  return paths;
}

/**
 * Classify raw `git diff -z` output. Malformed bytes fail closed.
 */
export function classifyNullDelimitedGitDiff(output) {
  try {
    return classifyChangedPaths(parseNullDelimitedGitPaths(output));
  } catch {
    return fullScopeSet();
  }
}
