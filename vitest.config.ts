// SPDX-License-Identifier: Apache-2.0

import { fileURLToPath, URL } from "node:url";
import { defineConfig } from "vitest/config";
import { PROCESS_TEST_TIMEOUT_MS } from "./scripts/lib/process-test-timeout.mjs";
import {
  DEADLINE_SENSITIVE_PROCESS_TEST_PATHS,
  NODE_TEST_PATHS,
  PROCESS_FIXTURE_TEST_PATHS,
  SLOW_SCRIPT_TEST_PATHS,
} from "./scripts/lib/script-test-projects.mjs";

const SCRIPT_SETUP = ["./scripts/vitest-setup.mjs"];
const EXCLUDE = ["**/.worktrees/**", "**/.claude-worktrees/**"];

export default defineConfig({
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./src", import.meta.url)),
    },
  },
  test: {
    // Report release failures as cases finish, retaining GitHub annotations.
    ...(process.env.DURE_RELEASE_VERIFICATION_ROOT
      ? {
          reporters: [
            "verbose" as const,
            ...(process.env.GITHUB_ACTIONS === "true"
              ? ["github-actions" as const]
              : []),
          ],
        }
      : {}),
    // Several fixture suites spawn Git, shell, and process-group children. Let
    // Vitest use only half the logical CPUs so those children can make progress
    // under shared-host contention without weakening the 5s test deadline.
    maxWorkers: "50%",
    exclude: EXCLUDE,
    // The two kinds of tests do different amounts of work, so their deadlines
    // differ.
    //
    // src/**: unit tests of pure modules and components. A test that needs more
    // than 5 seconds (the Vitest default) is designed wrong, not run on a slow
    // CI, and that rule stays. A file whose tests build real git repositories
    // or start node pays what the script tests below pay, so it takes their
    // limit by calling allowProcessTestTime() (src/test/processTests.ts).
    //
    // scripts/**: integration tests that really spawn node CLIs, git, manager
    // scripts and PTY fixtures. 1-5 seconds a case is normal even locally, and
    // more under contention on a shared CI runner. That was the 2026-07-30 red
    // main: ten "Test timed out in 5000ms" in deploy-dev-app,
    // ci-cargo-target-cache and hmux-remote-soak, all three suites that start
    // processes. A timeout on every file would repeat the same red in each new
    // script suite, so the project sets it once. hookTimeout rises with it:
    // fixture setup (git init, cloning a remote) pays the same spawn cost.
    //
    // Why 60 seconds: the verify job runs vitest under nice on the same runner
    // as a cargo build (ci.yml). There one ci-cargo-target-cache case went from
    // 0.8 s locally to over 20 s (25x). The script suites are a small part of
    // the whole run time, so a red from contention costs more than catching a
    // real hang late. Do not lower this with test(..., timeout): an override
    // below the project's silently wins and brings the same red back (53a6b5e1
    // was that case).
    projects: [
      {
        extends: true,
        test: {
          name: "src",
          include: ["src/**/*.test.ts", "src/**/*.test.tsx"],
          exclude: EXCLUDE,
          setupFiles: ["./src/test/setup.ts"],
        },
      },
      {
        extends: true,
        test: {
          name: "scripts",
          setupFiles: SCRIPT_SETUP,
          include: ["scripts/**/*.test.mjs"],
          exclude: [
            ...EXCLUDE,
            ...NODE_TEST_PATHS,
            ...DEADLINE_SENSITIVE_PROCESS_TEST_PATHS,
            ...PROCESS_FIXTURE_TEST_PATHS,
            ...SLOW_SCRIPT_TEST_PATHS,
          ],
          testTimeout: PROCESS_TEST_TIMEOUT_MS,
          hookTimeout: PROCESS_TEST_TIMEOUT_MS,
        },
      },
      {
        extends: true,
        test: {
          name: "scripts-slow",
          setupFiles: SCRIPT_SETUP,
          include: SLOW_SCRIPT_TEST_PATHS,
          exclude: EXCLUDE,
          testTimeout: PROCESS_TEST_TIMEOUT_MS,
          hookTimeout: PROCESS_TEST_TIMEOUT_MS,
        },
      },
      {
        extends: true,
        test: {
          name: "scripts-deadline",
          setupFiles: SCRIPT_SETUP,
          include: DEADLINE_SENSITIVE_PROCESS_TEST_PATHS,
          exclude: EXCLUDE,
          // These suites assert user-visible 1.5-2.5s deadlines. Run one file
          // at a time so sibling child-process fixtures cannot consume the
          // deadline they are meant to measure. The deadlines stay strict.
          maxWorkers: 1,
          testTimeout: PROCESS_TEST_TIMEOUT_MS,
          hookTimeout: PROCESS_TEST_TIMEOUT_MS,
        },
      },
      {
        extends: true,
        test: {
          name: "scripts-process",
          setupFiles: SCRIPT_SETUP,
          include: PROCESS_FIXTURE_TEST_PATHS,
          exclude: EXCLUDE,
          // Each file already bounds its own useful concurrency. The script
          // runner gives every file a separate Vitest invocation so unrelated
          // Git remotes and process-ownership fixtures never overlap.
          maxWorkers: 1,
          testTimeout: PROCESS_TEST_TIMEOUT_MS,
          hookTimeout: PROCESS_TEST_TIMEOUT_MS,
        },
      },
    ],
  },
});
