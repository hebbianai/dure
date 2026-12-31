export const DEADLINE_SENSITIVE_PROCESS_TEST_PATHS = Object.freeze([
  "scripts/dure-cli-hmux.test.mjs",
  "scripts/dure-cli-ls.test.mjs",
  "scripts/dure-cli-orchestration-status.test.mjs",
  "scripts/dure-cli-read-latency.test.mjs",
  "scripts/dure-cli-wait.test.mjs",
  "scripts/lib/dev-hmux-tool.test.mjs",
  "scripts/lib/process-identity-relations.test.mjs",
  "scripts/qa/hmux-remote-soak.test.mjs",
  "scripts/qa/lib/bounded-owned-process-group.test.mjs",
  "scripts/qa/lib/owned-process-group.test.mjs",
  "scripts/qa/spawn-prompt-ssh-receipt-loss-smoke.test.mjs",
  "scripts/run-hmux-tests.preparation.test.mjs",
  "scripts/run-hmux-tests.test.mjs",
]);

export const PROCESS_FIXTURE_TEST_PATHS = Object.freeze([
  "scripts/dure-cli-diagnostics.test.mjs",
  "scripts/dure-cli-install.test.mjs",
  "scripts/dure-cli-mutation-lock.test.mjs",
  "scripts/lib/dev-launch-supervisor.test.mjs",
  "scripts/lib/dev-launch-supervisor.retirement-failure.test.mjs",
  "scripts/lib/process-group-witness.test.mjs",
  "scripts/provision-hmux-remote.test.mjs",
  "scripts/queue-dev-app-deploy.test.mjs",
  "scripts/qa/lib/tauri-app-launch.test.mjs",
  "scripts/qa/lib/tauri-app-runner.test.mjs",
  "scripts/qa/pane-app-restart-app.test.mjs",
  "scripts/run-dev-app.frontend-authority.test.mjs",
  "scripts/run-dev-app.test.mjs",
  "scripts/run-dev-frontend.test.mjs",
  "scripts/run-dev-launch-child.test.mjs",
]);

// The files that take longest: together about as long as all the others of the
// `scripts` project, so public CI runs the two projects side by side (#2866).
export const SLOW_SCRIPT_TEST_PATHS = Object.freeze([
  "scripts/deploy-dev-app.test.mjs",
  "scripts/dure-cli-client-pane.test.mjs",
  "scripts/dure-cli-command-group-help.test.mjs",
  "scripts/dure-cli-computer.test.mjs",
  "scripts/dure-cli-newer-backend.test.mjs",
  "scripts/dure-cli-send-session.test.mjs",
  "scripts/public-ci.test.mjs",
  "scripts/release-public.test.mjs",
]);

// node:test suites. Tests outside scripts/ run only when a project lists them.
export const NODE_TEST_PATHS = Object.freeze([
  "cli/lib/provider-launch-selection.test.mjs",
  "cli/lib/work-levels.test.mjs",
  "scripts/qa/fixtures/omp.test.mjs",
  "scripts/qa/managed-antigravity-hooks.test.mjs",
  "scripts/qa/managed-gemini-hooks.test.mjs",
  "scripts/qa/managed-hook-report.test.mjs",
  "scripts/qa/managed-openclaude-hooks.test.mjs",
  "scripts/qa/managed-opencode-plugin.test.mjs",
  "scripts/qa/managed-qwen-hooks.test.mjs",
  "scripts/qa/mobile-live.test.mjs",
  "scripts/qa/workspace-native-focus-client.test.mjs",
]);

export const SCRIPT_TEST_PROJECTS = Object.freeze([
  Object.freeze({
    name: "scripts-node",
    runner: "node",
    paths: NODE_TEST_PATHS,
    separateInvocations: true,
  }),
  Object.freeze({ name: "scripts", paths: null }),
  Object.freeze({ name: "scripts-slow", paths: SLOW_SCRIPT_TEST_PATHS }),
  Object.freeze({
    name: "scripts-deadline",
    paths: DEADLINE_SENSITIVE_PROCESS_TEST_PATHS,
    separateInvocations: true,
  }),
  Object.freeze({
    name: "scripts-process",
    paths: PROCESS_FIXTURE_TEST_PATHS,
    separateInvocations: true,
  }),
]);

// The jobs of the public checks that run the projects with separate invocations.
// Each job prepares one runner, which takes a minute, and then runs its files one
// after the other (ci-script-test-group.mjs). Most files take a few seconds, so a
// job for each spent far more on preparing than on testing (#1598). No group takes
// much longer than the slowest file, which needs five minutes.
const LAUNCH_TEST_PATHS = Object.freeze(
  PROCESS_FIXTURE_TEST_PATHS.filter(
    (path) =>
      ![
        "scripts/run-dev-app.frontend-authority.test.mjs",
        "scripts/queue-dev-app-deploy.test.mjs",
        "scripts/run-dev-app.test.mjs",
      ].includes(path),
  ),
);
export const SCRIPT_TEST_GROUPS = Object.freeze({
  "frontend authority": Object.freeze(["scripts/run-dev-app.frontend-authority.test.mjs"]),
  "launch and processes": LAUNCH_TEST_PATHS,
  "app deploy": Object.freeze(["scripts/queue-dev-app-deploy.test.mjs", "scripts/run-dev-app.test.mjs"]),
  "deadlines": Object.freeze([...DEADLINE_SENSITIVE_PROCESS_TEST_PATHS, ...NODE_TEST_PATHS]),
});

export function scriptTestProjectForPath(path) {
  return (
    SCRIPT_TEST_PROJECTS.find((project) => project.paths?.includes(path))?.name ??
    "scripts"
  );
}

export function vitestArguments(project, paths = []) {
  return ["pnpm", "exec", "vitest", "run", "--project", project, ...paths];
}

/** The command that runs these files of a project, or all of it. */
export function projectInvocation(project, paths = []) {
  return project.runner === "node"
    ? { command: process.execPath, args: ["--test", ...paths] }
    : { command: "corepack", args: vitestArguments(project.name, paths) };
}
