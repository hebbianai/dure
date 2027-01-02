import fs from "node:fs";
import nodePath from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { moduleImportClosure } from "./lib/module-import-closure.mjs";
import {
  classifyChangedPaths,
  classifyNullDelimitedGitDiff,
  decidesChecks,
  gitDiffNameOnlyArgs,
  onSensitiveGround,
  parseNullDelimitedGitPaths,
  PUSH_GATE_SCOPES,
  suiteOwnsPath,
  verificationScopesRequireHeavyRuntime,
  verificationScopesRequireRootNodeDependencies,
} from "./lib/push-gate-scope.mjs";

function rootManifest({ scripts = {}, ...fields } = {}) {
  return JSON.stringify({ name: "dure", private: true, ...fields, scripts });
}

function classifyRootManifestChange(before, after) {
  return classifyChangedPaths(["package.json"], {
    packageManifest: { before, after },
  });
}

describe("push-gate-scope", () => {
  it("returns a canonical sorted scope union for mixed paths", () => {
    expect(
      classifyChangedPaths([
        "mobile/src/App.tsx",
        "src-tauri/src/lib.rs",
        "src/App.tsx",
        "crates/hebbian-process-sampler/src/lib.rs",
        "crates/dure-app/src/lib.rs",
        "crates/hebbian-bounded-process/src/lib.rs",
        "mobile/src-tauri/src/lib.rs",
      ]),
    ).toEqual([
      "app-core",
      "desktop",
      "frontend",
      "hmux-core",
      "mobile-rust",
      "mobile-web",
      "process",
      "sampler",
    ]);
  });

  it.each([
    "src-tauri/src/hmux/mod.rs",
    "src-tauri/vendor/tauri-runtime/src/webview.rs",
  ])("keeps the desktop-only change %s in the desktop scope", (path) => {
    expect(classifyChangedPaths([path])).toEqual(["desktop"]);
  });

  it("does not add mobile gates to an hmux-runtime-only change", () => {
    expect(classifyChangedPaths(["hmux/crates/hmux-runtime/src/main.rs"])).toEqual([
      "hmux-core",
    ]);
  });

  it("selects every Rust consumer of the terminal-state protocol crate", () => {
    for (const path of [
      "hmux/crates/terminal-state-protocol/schema/terminal/state/model/v1/model.proto",
      "hmux/crates/terminal-state-protocol/Cargo.toml",
      "hmux/crates/terminal-state-protocol/src/lib.rs",
      "hmux/crates/terminal-state-protocol/src/generated.rs",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual([
        "app-core",
        "desktop",
        "hmux-core",
        "hmux-mobile-compat",
        "mobile-rust",
        "terminal-state-protocol",
      ]);
    }
  });

  it("selects the frontend consumer and deterministic protocol checks for TypeScript state", () => {
    for (const path of [
      "src/contracts/terminalStateProtocol.ts",
      "src/contracts/generated/terminalState/terminal/state/model/v1/model_pb.ts",
      "src/lib/terminal/state/terminalViewportFrameReplica.ts",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual([
        "frontend",
        "terminal-state-protocol",
      ]);
    }
  });

  it("keeps protocol-only tests and codegen tooling inside the deterministic leaf gate", () => {
    for (const path of [
      "hmux/crates/terminal-state-protocol/tests/golden_compat.rs",
      "hmux/crates/terminal-state-protocol/tools/check_generated.mjs",
      "hmux/xtask/terminal-state-protocol-codegen/src/bin/generate_terminal_state_protocol.rs",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual([
        "terminal-state-protocol",
      ]);
    }
    // The phone's terminal width test compiles its recorded frames in.
    expect(
      classifyChangedPaths(["hmux/crates/terminal-state-protocol/fixtures/terminal-viewport-frame-part-0-v1.bin"]),
    ).toEqual(["mobile-rust", "terminal-state-protocol"]);
  });

  it("includes transitive desktop and public API consumers without adding mobile", () => {
    // No Hmux crate links the team space's, and they link none of Hmux's.
    for (const path of [
      "crates/dure-app/src/lib.rs",
      "crates/dure-app/team/src/lib.rs",
      "crates/dure-app/team-sqlite/src/schema.sql",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual([
        "app-core",
        "desktop",
        "frontend",
      ]);
    }
    // The CLI's SSH tests and Hmux's SSH route test read the backend client's vectors.
    expect(
      classifyChangedPaths(["crates/dure-app/backend-client/testdata/ssh-reference-failures.json"]),
    ).toEqual(["app-core", "desktop", "frontend", "hmux-core", "script-tests"]);
    // The CLI's notify test reads the notice rules' table.
    expect(
      classifyChangedPaths(["crates/dure-hub-protocol/testdata/notice-text-v1.json"]),
    ).toContain("script-tests");
    expect(classifyChangedPaths(["crates/dure-hub-protocol/src/push.rs"])).not.toContain(
      "script-tests",
    );
    // Hmux's and the process crates' tests compile the fixture writer in, and
    // the phone links hmux-client.
    expect(
      classifyChangedPaths(["crates/dure-app/control-plane/src/fixture_executable.rs"]),
    ).toEqual(["app-core", "desktop", "frontend", "hmux-core", "hmux-mobile-compat", "mobile-rust", "process", "sampler"]);
    // `hmux mobile-gateway`, the runtime's state-report broker and the session
    // starter use these, so Hmux is a consumer too.
    for (const path of [
      "crates/dure-app/code-signature/src/lib.rs",
      "crates/dure-app/hub-conversation/src/transcript.rs",
      "crates/dure-app/private-files/src/account_folder.rs",
      "crates/dure-app/provider-hooks/src/claude.rs",
      "crates/dure-app/provider-transcript/src/lib.rs",
      "crates/dure-app/source-control/src/numstat.rs",
      "crates/dure-app/source-control/Cargo.toml",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual([
        "app-core",
        "desktop",
        "frontend",
        "hmux-core",
      ]);
    }
    expect(classifyChangedPaths(["crates/hebbian-bounded-process/src/lib.rs"])).toEqual([
      "app-core",
      "desktop",
      "hmux-core",
      "process",
    ]);
    // The control plane links the sampler.
    expect(classifyChangedPaths(["crates/hebbian-process-sampler/src/lib.rs"])).toEqual([
      "app-core",
      "desktop",
      "hmux-core",
      "sampler",
    ]);
    // hmux-session-protocol re-exports its provider identity, so the phone,
    // which speaks the Hmux protocol, links that too.
    expect(classifyChangedPaths(["crates/hebbian-process-sampler/agent-provider/src/lib.rs"])).toEqual([
      "app-core",
      "desktop",
      "hmux-core",
      "hmux-mobile-compat",
      "mobile-rust",
      "sampler",
    ]);
    // The sampler and the frontend provider catalog read one executable vector.
    expect(
      classifyChangedPaths(["crates/hebbian-process-sampler/testdata/agent-executables-v1.json"]),
    ).toEqual(["frontend", "sampler"]);
  });

  it("gives the sampler scope to what the sampler's own tests build, and not to what links it", () => {
    // Its workspace: the crate and its agent provider member, with their
    // manifests and the one lockfile.
    for (const path of [
      "crates/hebbian-process-sampler/Cargo.toml",
      "crates/hebbian-process-sampler/Cargo.lock",
      "crates/hebbian-process-sampler/agent-provider/Cargo.toml",
    ]) {
      expect(classifyChangedPaths([path]), path).toContain("sampler");
    }
    // Crates that link the sampler build it without its tests.
    for (const path of [
      "hmux/crates/hmux-host/src/lib.rs",
      "hmux/crates/hmux-session-protocol/src/lib.rs",
      "crates/dure-app/src/lib.rs",
      "src-tauri/src/lib.rs",
      "mobile/src-tauri/src/lib.rs",
    ]) {
      expect(classifyChangedPaths([path]), path).not.toContain("sampler");
    }
  });

  // The hub wire format is the one definition both halves link. Gating only its
  // own tests would let a field-order change land green and fail on a desk, with
  // a phone in hand — which is the failure this crate exists to prevent.
  it("gates the hub protocol through both the phone and the laptop that link it", () => {
    // `hmux mobile-gateway` speaks it over SSH, so Hmux links it as well.
    expect(classifyChangedPaths(["crates/dure-hub-protocol/src/offer.rs"])).toEqual([
      "app-core",
      "desktop",
      "hmux-core",
      "hub-client",
      "hub-protocol",
      "mobile-rust",
      "relay",
      "team-qa",
    ]);
  });

  it("gates the hub client through its own suite and those that test with it", () => {
    for (const path of ["crates/dure-hub-client/src/lib.rs", "crates/dure-hub-client/Cargo.lock"]) {
      expect(classifyChangedPaths([path])).toEqual([
        "app-core",
        "desktop",
        "hub-client",
        "mobile-rust",
        "team-qa",
      ]);
    }
  });

  it("gates the team scenarios through their own suite and both ends they run against", () => {
    for (const path of ["crates/dure-team-qa/src/fake.rs", "crates/dure-team-qa/Cargo.lock"]) {
      expect(classifyChangedPaths([path])).toEqual(["app-core", "desktop", "team-qa"]);
    }
  });

  // The relay links the protocol crate, not the other way round. A change to
  // the deployed service must not drag the phone gates along; the desktop
  // comes along only because its team end-to-end test dials a real relay.
  it("gates a relay change through the suites that dial a real relay", () => {
    expect(classifyChangedPaths(["crates/dure-relay/src/lib.rs"])).toEqual([
      "app-core",
      "desktop",
      "hub-client",
      "relay",
      "team-qa",
    ]);
    // 폰은 릴레이 크레이트를 링크하지 않는다 — 릴레이로 나가 붙는 것은
    // 노트북이고, 폰은 그 결과로 이어진 소켓만 본다.
    expect(classifyChangedPaths(["crates/dure-relay/src/lib.rs"])).not.toContain("mobile-rust");
  });

  // Nothing in the repository links the feedback intake — not even as a
  // dev-dependency, which is what pulls `app-core` into a relay change — so
  // its own verification is the whole consumer set. Before it had a scope
  // the crate matched no branch at all: fail-closed to every gate, which
  // sounds safe but meant `pnpm feedback:verify` was in no gate's plan, so
  // the one suite that actually covers this crate never ran on a push.
  it("gates the feedback intake through its own verification only", () => {
    expect(
      classifyChangedPaths(["crates/dure-feedback-intake/src/sink.rs"]),
    ).toEqual(["feedback"]);
    expect(
      classifyChangedPaths(["crates/dure-feedback-intake/Cargo.toml"]),
    ).toEqual(["feedback"]);
  });

  it("gates files that a Rust job's tests read from another folder", () => {
    expect(classifyChangedPaths(["src-tauri/resources/managed-claude-hook.py"])).toEqual([
      "app-core",
      "desktop",
      "hmux-core",
    ]);
    expect(classifyChangedPaths(["src-tauri/src/managed_hook_rendering.rs"])).toEqual(["app-core", "desktop"]);
    expect(classifyChangedPaths(["scripts/qa/fixtures/claude-background-work.json"])).toEqual([
      "app-core",
      "qa-tooling",
    ]);
    expect(classifyChangedPaths(["src-tauri/src/dure_backend_transport/operations.json"])).toEqual([
      "app-core",
      "desktop",
    ]);
    expect(classifyChangedPaths(["src/lib/platform/errorReportValues.json"])).toEqual(["desktop", "frontend"]);
  });

  it("gates the generated Dure app contract only through its exact consumers", () => {
    expect(
      classifyChangedPaths([
        "src/contracts/generated/extensionContracts.ts",
      ]),
    ).toEqual(["app-core", "desktop", "frontend"]);
  });

  it("gates the control-plane capability manifest through its exact consumers", () => {
    expect(
      classifyChangedPaths(["cli/lib/control-plane-build-identity.json"]),
    ).toEqual(["app-core", "desktop", "frontend", "script-tests"]);
  });

  it("routes design evidence and engine paths to the design-coverage gate only", () => {
    for (const path of [
      "design/SOUL.md",
      "design/GLASS.md",
      "design/WRITING.md",
      "design/SOUL.web.md",
      "design/CLAUDE.mobile.md",
      "design/engine/cli.ts",
      "design/engine/judge.test.ts",
      "design/glass-mockups/Glass IDE v8.dc.html",
      "design/mockups/spaces/SpacesPane/default.html",
      "design/design-coverage-baseline.json",
      "design/inventory.overrides.yaml",
      "design/raw-color-allowlist.json",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual(["design-coverage"]);
    }
  });

  it("routes DESIGN.md to the coverage judgment (token documentation input)", () => {
    expect(classifyChangedPaths(["DESIGN.md"])).toEqual(["design-coverage"]);
  });

  it("fails closed on unknown design/ paths", () => {
    expect(classifyChangedPaths(["design/render-farm.bin"])).toEqual(PUSH_GATE_SCOPES);
    expect(classifyChangedPaths(["design/tools/helper.mjs"])).toEqual(PUSH_GATE_SCOPES);
    expect(classifyChangedPaths(["design/specs/hidden.mjs"])).toEqual(PUSH_GATE_SCOPES);
  });

  it("keeps the engine's declared scan root and token sources classified", () => {
    // AGENTS.md requires that adding a scan root or token source extends the
    // classifier in the same change. The engine declares them as module-private
    // constants, so this contract reads them out of the source: renaming one
    // fails here and forces the classifier to be reviewed alongside it.
    const declarations = [
      ["design/engine/surface-scanner.ts", /const COMPONENT_ROOT = "([^"]+)"/],
      ["design/engine/token-scanner.ts", /const TOKEN_SOURCE = "([^"]+)"/],
      [
        "design/engine/token-scanner.ts",
        /const RUNTIME_THEME_MODULE = "([^"]+)"/,
      ],
    ];
    const repositoryRoot = nodePath.resolve(
      nodePath.dirname(fileURLToPath(import.meta.url)),
      "..",
    );

    for (const [file, pattern] of declarations) {
      const match = fs
        .readFileSync(nodePath.join(repositoryRoot, file), "utf8")
        .match(pattern);
      expect(match, `${file} ${pattern}`).not.toBeNull();
      // A root is a directory; probe it with a file the scanner would read.
      const declared = match[1];
      const probe = nodePath.extname(declared)
        ? declared
        : `${declared}/Probe.tsx`;
      expect(classifyChangedPaths([probe]), probe).toContain("design-coverage");
    }
  });

  it("keeps the design-coverage gate runtime-free and node-dependent", () => {
    expect(verificationScopesRequireHeavyRuntime(["design-coverage"])).toBe(
      false,
    );
    expect(
      verificationScopesRequireRootNodeDependencies(["design-coverage"]),
    ).toBe(true);
  });

  it("keeps the raw-color gate surface inside the design-coverage classifier surface", async () => {
    // verify:push:design-coverage runs this suite, so an engine push that moves
    // GATE_ENFORCED_PREFIXES outside the classifier surface fails its own gate.
    // Budget regressions gate only paths whose pushes select the coverage
    // judgment — otherwise a regression lands green through another gate and
    // poisons the design gate for unrelated agents.
    const { GATE_ENFORCED_PREFIXES } = await import("../design/engine/raw-color-scanner.ts");
    for (const prefix of GATE_ENFORCED_PREFIXES) {
      expect(
        classifyChangedPaths([`${prefix}anything/Sample.tsx`]),
        prefix,
      ).toContain("design-coverage");
    }
  });

  it("selects the coverage judgment for every src file the engine imports", () => {
    // The engine is otherwise isolated from src/, but its contract tests import
    // the exact product modules they assert parity against. A push that changes
    // one of those must run the gate it can break, so the import closure and the
    // classifier's denominator list are not allowed to drift apart.
    const engineDir = nodePath.resolve(
      nodePath.dirname(fileURLToPath(import.meta.url)),
      "../design/engine",
    );
    const imported = new Set();
    for (const entry of fs.readdirSync(engineDir)) {
      if (!entry.endsWith(".ts")) continue;
      const source = fs.readFileSync(nodePath.join(engineDir, entry), "utf8");
      for (const match of source.matchAll(
        /from\s+["'](?:\.\.\/)+(src\/[^"']+)["']/g,
      )) {
        imported.add(match[1]);
      }
    }

    expect(imported.size).toBeGreaterThan(0);
    for (const specifier of imported) {
      expect(classifyChangedPaths([specifier]), specifier).toContain(
        "design-coverage",
      );
    }
  });

  it("adds the coverage judgment to declared scan-root and token-source pushes", () => {
    for (const entry of [
      "src/components/spaces/SpacesPane.tsx",
      "src/components/newcluster/Fresh.tsx",
      "src/index.css",
      "src/lib/theme/oklch.ts",
      "src/lib/theme/themeStyle.ts",
    ]) {
      expect(classifyChangedPaths([entry]), entry).toEqual([
        "design-coverage",
        "frontend",
      ]);
    }
    // Ordinary frontend paths must NOT drag the design gate in.
    expect(classifyChangedPaths(["src/lib/theme/resolveTheme.ts"])).toEqual(["frontend"]);
    expect(classifyChangedPaths(["src/store.ts"])).toEqual(["frontend"]);
  });

  it("fails closed for the retired legacy session daemon tree", () => {
    // hebbian-session/ was deleted with the legacy runtime retirement
    // (2026-08-16); any stray path there is an unknown input again.
    expect(classifyChangedPaths(["hebbian-session/src/main.rs"])).toEqual(
      PUSH_GATE_SCOPES,
    );
  });

  it("gates desktop and mobile consumers of shared Hmux APIs", () => {
    for (const path of [
      "hmux/crates/hmux-client/src/connection.rs",
      "hmux/crates/hmux-host/src/local_protocol/wire_frame.rs",
      "hmux/crates/hmux-local-platform/src/lib.rs",
      "hmux/crates/hmux-runtime-contract/src/lib.rs",
      "hmux/crates/hmux-session-protocol/src/lib.rs",
      "hmux/crates/hmux-ssh-transport/src/lib.rs",
      "hmux/protocol/standalone-create-operation-v1.json",
    ]) {
      // crates/dure-app links these crates, so app core is gated too.
      expect(classifyChangedPaths([path])).toEqual([
        "app-core",
        "desktop",
        "hmux-core",
        "hmux-mobile-compat",
        "mobile-rust",
      ]);
    }
  });

  it("keeps private Hmux test modules on the Hmux core gate", () => {
    for (const path of [
      "hmux/crates/hmux-host/src/session_host/tests.rs",
      "hmux/crates/hmux-runtime-contract/src/wire/tests/compatibility.rs",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual(["hmux-core"]);
    }
    // The phone's lint compiles hmux-client with its tests, so one that uses
    // what only a computer's build has breaks it (#3381, #3449). No other
    // consumer compiles them.
    for (const path of [
      "hmux/crates/hmux-client/src/recovery_journal/tests.rs",
      "hmux/crates/hmux-client/src/recovery_journal/managed_create_ledger/tests/older_runtimes.rs",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual(["hmux-core", "hmux-mobile-compat"]);
    }
    // These run on Windows too, beside the desktop's compile check.
    expect(
      classifyChangedPaths(["hmux/crates/hmux-local-platform/src/private_storage/tests.rs"]),
    ).toEqual(["desktop", "hmux-core"]);

    expect(
      classifyChangedPaths([
        "hmux/crates/hmux-client/src/recovery_journal/tests.rs",
        "hmux/crates/hmux-client/src/recovery_journal.rs",
      ]),
    ).toEqual([
      "app-core",
      "desktop",
      "hmux-core",
      "hmux-mobile-compat",
      "mobile-rust",
    ]);
  });

  it("gates the pairing host the phone's pairing tests start through the phone", () => {
    expect(classifyChangedPaths(["hmux/crates/hmux-cli/src/pairing/connection.rs"])).toEqual([
      "hmux-core",
      "mobile-rust",
    ]);
    // Its own tests stay on the Hmux core gate.
    expect(classifyChangedPaths(["hmux/crates/hmux-cli/src/pairing/tests.rs"])).toEqual(["hmux-core"]);
    expect(classifyChangedPaths(["hmux/crates/hmux-cli/src/session_list.rs"])).toEqual(["hmux-core"]);
  });

  it("keeps local-runtime-only Hmux implementation changes off mobile gates", () => {
    for (const path of [
      "hmux/crates/hmux-host/src/session_host.rs",
      "hmux/crates/hmux-host/src/terminal_replay/ghostty_core.rs",
      "hmux/crates/hmux-client/src/runtime_broker.rs",
      "hmux/crates/hmux-client/src/transport/unix_socket.rs",
      "hmux/crates/hmux-session-starter/src/client.rs",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual([
        "app-core",
        "desktop",
        "hmux-core",
      ]);
    }
    expect(onSensitiveGround("hmux/crates/hmux-session-starter/src/client.rs")).toBe(true);
    expect(onSensitiveGround("crates/dure-app/control-plane/src/macos_starter_launch.rs")).toBe(true);
    expect(onSensitiveGround("crates/dure-app/control-plane/src/macos_starter_cleanup.rs")).toBe(true);
  });

  it("names the suites whose tests cover a path themselves, each of which the path selects", () => {
    const suites = ["app-core", "desktop", "hmux-core"];
    for (const [path, owners] of [
      ["crates/dure-app/team/src/lib.rs", ["app-core"]],
      ["crates/dure-app/presence/src/lib.rs", ["app-core", "desktop"]],
      ["crates/dure-app/dictation/src/whisper.rs", ["app-core", "desktop"]],
      ["crates/hebbian-process-sampler/src/lib.rs", ["desktop"]],
      ["crates/hebbian-bounded-process/src/lib.rs", []],
      ["crates/dure-hub-protocol/src/lib.rs", ["app-core"]],
      ["mobile/push-service/service.mjs", ["app-core"]],
      ["src-tauri/src/lib.rs", ["desktop"]],
      ["src-tauri/src/dure_backend_transport/operations.json", ["app-core", "desktop"]],
      ["src-tauri/src/managed_hook_rendering.rs", ["app-core", "desktop"]],
      ["src-tauri/resources/managed-claude-hook.py", ["app-core", "desktop", "hmux-core"]],
      ["scripts/qa/fixtures/claude-background-work.json", ["app-core"]],
      ["hmux/crates/hmux-client/src/lib.rs", ["hmux-core"]],
      ["scripts/app-core-tests.mjs", ["app-core"]],
      ["scripts/lib/control-plane-tests.mjs", ["app-core"]],
      ["scripts/lib/cargo-tests.mjs", ["app-core"]],
      ["scripts/app-core-tests.test.mjs", []],
      ["cli/dure.mjs", ["app-core"]],
      ["cli/lib/control-plane-build-identity.json", ["app-core"]],
      ["cli/lib/backend-capability-limit.json", ["app-core"]],
      ["cli/lib/mcp-memory-worker.sha256", ["app-core"]],
      ["plugins/beads/dure-plugin.json", ["app-core", "desktop"]],
      ["crates/dure-app/backend-client/testdata/profile-ssh-options.json", ["app-core", "hmux-core"]],
      ["crates/dure-app/control-plane/src/fixture_executable.rs", ["app-core", "desktop", "hmux-core"]],
      ["cli/lib/managed-rehost-status.mjs", ["app-core", "hmux-core"]],
      // The CLI's own tests, documents and shared inputs belong to none of them.
      ["cli/lib/provider-launch-selection.test.mjs", []],
      ["cli/lib/ssh-command.d.mts", []],
      ["hmux/README.md", []],
      ["hmux/docs/notes.md", []],
      ["package.json", []],
      [".github/workflows/public-repository.yml", []],
    ]) {
      expect(suites.filter((suite) => suiteOwnsPath(suite, path)), path).toEqual(owners);
      expect(classifyChangedPaths([path]), path).toEqual(expect.arrayContaining(owners));
    }
  });

  it("maps mobile web and Rust trees independently", () => {
    expect(classifyChangedPaths(["mobile/src/App.tsx"])).toEqual(["mobile-web"]);
    expect(classifyChangedPaths(["mobile/src-tauri/src/lib.rs"])).toEqual(["mobile-rust"]);
    expect(classifyChangedPaths(["mobile/testdata/alert-reply-taps.json"])).toEqual([
      "mobile-rust",
      "mobile-web",
    ]);
    expect(
      classifyChangedPaths(["mobile/src/App.tsx", "mobile/src-tauri/src/lib.rs"]),
    ).toEqual(["mobile-rust", "mobile-web"]);
  });

  it("includes the native signed-request consumer when the push service changes", () => {
    for (const path of ["mobile/push-service/service.mjs", "mobile/push-service/apns.mjs", "mobile/push-service/Dockerfile"]) {
      expect(classifyChangedPaths([path]), path).toEqual(["app-core", "desktop", "mobile-web"]);
    }
  });

  it("lets documentation, internal Marketing Labs Markdown, generated product media, AGENTS, and Beads metadata skip code gates", () => {
    expect(
      classifyChangedPaths([
        "docs/architecture/session.md",
        "docs/public/.mintignore",
        "docs/public/images/workspace-overview.png",
        "docs/public/videos/workspace-overview.webm",
        "hmux/docs/protocol-v1.md",
        "marketing-labs/OPERATING_SYSTEM.md",
        "marketing-labs/experiments/ML-THR-001-ACCOUNT-REACTIVATION.md",
        "docs/readme/media/workspace-tour.webp",
        "hmux/AGENTS.md",
        ".beads/issues.jsonl",
        "README.md",
      ]),
    ).toEqual([]);
  });

  it("lets an unlisted repository-root document skip code gates", () => {
    // A stray root note (PLAN.md, NOTES.md) used to expand to every gate, which
    // made the cheapest possible change the most expensive one to land.
    expect(classifyChangedPaths(["NOTES.md", "PLAN.md", "SCRATCH.txt"])).toEqual(
      [],
    );
  });

  it("keeps DESIGN.md on the coverage judgment despite the root document rule", () => {
    expect(classifyChangedPaths(["DESIGN.md"])).toEqual(["design-coverage"]);
  });

  it("keeps markdown compiled into product code fail-closed", () => {
    // cli/skills/**/SKILL.md is shipped content of the dure-cli package
    // (cli/package.json "files" lists skills) and is read by
    // scripts/skills-commands.test.mjs, and plugins/**/SKILL.md is
    // include_bytes!'d by src-tauri, so the root document rule must never
    // reach a nested path.
    for (const path of [
      "cli/skills/dure/SKILL.md",
      "plugins/beads/agents/claude/plugins/dure-beads/skills/beads/SKILL.md",
      "sub/dir/NOTES.md",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual(PUSH_GATE_SCOPES);
    }
  });

  it("still selects code consumers when public docs and product code change together", () => {
    expect(
      classifyChangedPaths([
        "docs/public/images/workspace-overview.png",
        "src/App.tsx",
      ]),
    ).toEqual(["frontend"]);
  });

  it("isolates known media tooling while retaining its exact frontend consumers", () => {
    expect(
      classifyChangedPaths([
        "tools/media-capture/capture.mjs",
        "tools/media-capture/providers/hmux-live-source.mjs",
        "scripts/media-capture-contract.test.mjs",
      ]),
    ).toEqual(["tooling"]);
    expect(classifyChangedPaths(["src/qa.ts"])).toEqual([
      "qa-tooling",
      "tooling",
    ]);
    expect(classifyChangedPaths(["src/lib/qa/qaHarnessGlobals.ts"])).toEqual([
      "qa-tooling",
      "tooling",
    ]);
    expect(
      classifyChangedPaths([
        "src/qa/hmuxWindowFocus.tsx",
        "scripts/qa/hmux-window-background-client.mjs",
      ]),
    ).toEqual(["qa-tooling"]);
    expect(
      classifyChangedPaths([
        "tools/media-capture/scenarios.mjs",
        "src/App.tsx",
      ]),
    ).toEqual(["frontend", "tooling"]);
  });

  it("runs script test-only changes without selecting product runtimes", () => {
    expect(
      classifyChangedPaths(["scripts/dev-deploy-executor-files.json"]),
    ).toEqual(["script-tests"]);
    // check-public-docs-downloads.test.mjs reads the published site config.
    expect(classifyChangedPaths(["docs/public/docs.json"])).toEqual([
      "script-tests",
    ]);
    expect(
      classifyChangedPaths([
        "scripts/architecture-fitness-base.test.mjs",
        "scripts/qa/lib/evidence-bundle.test.mjs",
      ]),
    ).toEqual(["script-tests"]);
    expect(
      classifyChangedPaths([
        "scripts/architecture-fitness-base.test.mjs",
        "scripts/lib/disk-space.mjs",
      ]),
    ).toEqual(["script-tests"]);
    expect(
      classifyChangedPaths([
        "scripts/lib/disk-space.mjs",
        "scripts/run-with-build-storage.mjs",
      ]),
    ).toEqual(["script-tests"]);
    expect(
      classifyChangedPaths(["scripts/architecture-fitness-baseline.json"]),
    ).toEqual(["frontend"]);
  });

  it("routes opaque script resources through their behavioral gates", () => {
    for (const path of [
      "scripts/qa/native/helper.py",
      "scripts/qa/native/helper.sh",
      "scripts/qa/native/helper.c",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual([
        "qa-tooling",
        "script-tests",
      ]);
    }
    for (const path of [
      "scripts/native/helper.py",
      "scripts/native/helper.sh",
      "scripts/native/helper.c",
      "scripts/native/helper.m",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual(["script-tests"]);
    }
  });

  it("runs known Dure CLI modules through script contracts and the app core tests that run the CLI", () => {
    for (const path of ["cli/dure.mjs", "cli/lib/orchestration-command.mjs", "cli/lib/control-plane-contract.mjs"]) {
      expect(classifyChangedPaths([path]), path).toEqual(["app-core", "script-tests"]);
    }
    // No Rust test runs the CLI's own tests.
    expect(
      classifyChangedPaths(["cli/lib/provider-launch-selection.test.mjs", "scripts/dure-cli-orchestration.test.mjs"]),
    ).toEqual(["script-tests"]);
    expect(classifyChangedPaths(["cli/install.sh"])).toEqual(
      PUSH_GATE_SCOPES,
    );
    expect(classifyChangedPaths(["cli/package.json"])).toEqual(
      PUSH_GATE_SCOPES,
    );
    expect(classifyChangedPaths(["cli/lib/generated-contract.json"])).toEqual(
      PUSH_GATE_SCOPES,
    );
  });

  // Hmux's tests run one CLI command against the real `hmux` and compare the two
  // answers. Selecting the 25-minute macOS job for everything the CLI loads would
  // run it for most CLI changes, so only the command's module and its imports do.
  // How cli/dure.mjs reads the options and starts `hmux` is checked on Linux
  // (dure-cli-hmux-rehost-status.test.mjs).
  const REHOST_STATUS = "cli/lib/managed-rehost-status.mjs";
  const root = fileURLToPath(new URL("..", import.meta.url));
  const filesUnder = (folder) =>
    fs
      .readdirSync(nodePath.join(root, folder), { recursive: true, withFileTypes: true })
      .filter((entry) => entry.isFile())
      .map((entry) => nodePath.relative(root, nodePath.join(entry.parentPath, entry.name)).split(nodePath.sep).join("/"));

  it("gates the CLI command Hmux's tests run, with everything its module imports", () => {
    const { importers, missing } = moduleImportClosure(root, [REHOST_STATUS]);
    expect(missing).toEqual([]);
    expect(importers.size).toBeGreaterThan(1);
    for (const path of importers.keys()) {
      expect(classifyChangedPaths([path]), path).toEqual(expect.arrayContaining(["app-core", "hmux-core", "script-tests"]));
    }
    // And no other CLI module.
    const selecting = filesUnder("cli").filter(
      (path) => path.endsWith(".mjs") && classifyChangedPaths([path]).includes("hmux-core"),
    );
    expect(selecting.filter((path) => !importers.has(path))).toEqual([]);
  });

  it("knows every Hmux source that starts the CLI, and that only one does in CI", () => {
    const OBSERVATION = "hmux/crates/hmux-cli/tests/managed_rehost_observation.rs";
    const SMOKE = "hmux/crates/hmux-runtime/tests/managed_smoke.rs";
    const IGNORED = [
      "hmux/crates/hmux-runtime/tests/managed_smoke/progress_cli.rs",
      "hmux/crates/hmux-runtime/tests/managed_smoke/rehost_cli.rs",
      "hmux/crates/hmux-runtime/tests/managed_smoke/rehost_cli/named.rs",
    ];
    const code = (path) => fs.readFileSync(nodePath.join(root, path), "utf8").replace(/^\s*\/\/.*$/gm, "");
    const count = (path, pattern) => [...code(path).matchAll(pattern)].length;
    const CLI_PATH = /\/cli["/]|"cli\/|join\("cli"\)/g;
    // A file that names cli/dure.mjs, a CLI module or the cli folder. A new one
    // here starts the CLI in the Hmux job unless its tests are ignored. If they
    // are not, select Hmux for the module behind the command, as above.
    const users = filesUnder("hmux/crates").filter(
      (path) => path.endsWith(".rs") && count(path, /dure\.mjs/g) + count(path, CLI_PATH) > 0,
    );
    const WORDS = "hmux/crates/hmux-cli/src/first_prompt_words.rs";
    const PACKAGES = "hmux/crates/hmux-runtime-contract/src/windows_launch.rs";
    expect(users.sort()).toEqual([OBSERVATION, SMOKE, WORDS, PACKAGES, ...IGNORED].sort());
    // This source names an agent's npm package and never starts a program.
    expect(count(PACKAGES, CLI_PATH)).toBe(1);
    expect(code(PACKAGES)).toContain('("amp", "@ampcode/cli")');
    expect(count(PACKAGES, /dure\.mjs|Command::new/g)).toBe(0);
    // This source compiles a CLI input but never starts the CLI.
    expect(count(WORDS, CLI_PATH)).toBe(1);
    expect(code(WORDS)).toContain('include_str!("../../../../cli/lib/first-prompt-words.json")');
    expect(count(WORDS, /dure\.mjs|Command::new/g)).toBe(0);

    for (const path of IGNORED) {
      expect(count(path, /#\[test\]/g), path).toBeGreaterThan(0);
      expect(count(path, /#\[ignore\b/g), path).toBe(count(path, /#\[test\]/g));
    }
    for (const path of [SMOKE, OBSERVATION]) {
      expect(count(path, /dure\.mjs/g), path).toBe(1);
      expect(count(path, CLI_PATH), path).toBe(1);
    }
    // The smoke's fixture starts the CLI only when it is asked to, by one ignored test.
    expect(code(SMOKE)).toMatch(
      /#\[ignore\b[^\]]*\]\s*fn dure_wait_observes_host_completion_without_an_app_server\(\) \{\s*codex_completion_fixture\(true\);\s*\}/,
    );
    expect(count(SMOKE, /codex_completion_fixture\(/g)).toBe(3);
    expect(count(SMOKE, /codex_completion_fixture\(false\)/g)).toBe(1);
    // These run in CI, and run the one command above.
    expect(count(OBSERVATION, /Command::new\("node"\)/g)).toBe(1);
    expect(code(OBSERVATION)).toMatch(/\.args\(\[\s*"hmux",\s*"rehost",\s*"status",?\s*\]\)/);
    expect(code("cli/dure.mjs")).toContain(
      `const { runManagedRehostStatus } = await import("./lib/${nodePath.basename(REHOST_STATUS)}");`,
    );
  });

  it("maps a root script-only manifest change to the referenced command scopes", () => {
    const before = rootManifest({
      scripts: { existing: "node scripts/existing.mjs" },
    });
    const after = rootManifest({
      scripts: {
        existing: "node scripts/existing.mjs",
        "test:control-plane-self-heal":
          "sh scripts/qa/control-plane-self-heal-smoke.sh",
      },
    });

    expect(classifyRootManifestChange(before, after)).toEqual([
      "qa-tooling",
      "script-tests",
    ]);
  });

  it("unions old and new script paths and follows package-script composition", () => {
    const before = rootManifest({
      scripts: {
        helper: "node scripts/existing.mjs",
        "test:moved": "node scripts/old.mjs",
      },
    });
    const after = rootManifest({
      scripts: {
        helper: "node scripts/existing.mjs",
        "test:moved": "sh scripts/qa/new-smoke.sh",
        "test:recursive": "corepack pnpm run helper",
      },
    });

    expect(classifyRootManifestChange(before, after)).toEqual([
      "qa-tooling",
      "script-tests",
    ]);
  });

  it("includes pre/post commands activated by a changed package script", () => {
    const before = rootManifest({
      scripts: { "pretest:new": "node src/preflight.ts" },
    });
    const after = rootManifest({
      scripts: {
        "pretest:new": "node src/preflight.ts",
        "test:new": "sh scripts/qa/new-smoke.sh",
      },
    });

    expect(classifyRootManifestChange(before, after)).toEqual([
      "frontend",
      "qa-tooling",
      "script-tests",
    ]);
  });

  it("treats semantically unchanged root manifests as an empty impact", () => {
    const before = '{"name":"dure","private":true,"scripts":{"check":"node scripts/check.mjs"}}';
    const after = JSON.stringify(
      {
        scripts: { check: "node scripts/check.mjs" },
        private: true,
        name: "dure",
      },
      null,
      2,
    );

    expect(classifyRootManifestChange(before, after)).toEqual([]);
  });

  it.each([
    ["dependencies", { dependencies: { react: "next" } }],
    ["workspaces", { workspaces: ["packages/*"] }],
    ["package manager", { packageManager: "pnpm@99" }],
  ])("keeps %s manifest changes fail-closed", (_label, fields) => {
    const before = rootManifest();
    const after = rootManifest(fields);
    expect(classifyRootManifestChange(before, after)).toEqual(PUSH_GATE_SCOPES);
  });

  it.each([
    ["build:frontend", "node scripts/build.mjs"],
    ["build-frontend", "node scripts/build.mjs"],
    ["prepare", "node scripts/prepare.mjs"],
    ["preinstall", "node scripts/install.mjs"],
  ])("keeps %s script changes fail-closed", (name, command) => {
    const before = rootManifest();
    const after = rootManifest({ scripts: { [name]: command } });
    expect(classifyRootManifestChange(before, after)).toEqual(PUSH_GATE_SCOPES);
  });

  it.each([
    "sh -c scripts/qa/smoke.sh",
    "node -e scripts/check.mjs",
    "sh scripts/qa/smoke.sh | tee result.log",
    "pnpm install",
    "unknown-tool scripts/check.mjs",
  ])("keeps ambiguous package command %s fail-closed", (command) => {
    const before = rootManifest();
    const after = rootManifest({ scripts: { "test:ambiguous": command } });
    expect(classifyRootManifestChange(before, after)).toEqual(PUSH_GATE_SCOPES);
  });

  it("does not reinterpret a package-manager command as a same-named script", () => {
    const before = rootManifest({
      scripts: { exec: "node scripts/existing.mjs" },
    });
    const after = rootManifest({
      scripts: {
        exec: "node scripts/existing.mjs",
        "test:ambiguous": "pnpm exec",
      },
    });
    expect(classifyRootManifestChange(before, after)).toEqual(PUSH_GATE_SCOPES);
  });

  it("does not treat a documentation path as a gate-free executable", () => {
    const before = rootManifest();
    const after = rootManifest({
      scripts: { "test:ambiguous": "docs/readme/media/workspace-tour.webp" },
    });
    expect(classifyRootManifestChange(before, after)).toEqual(PUSH_GATE_SCOPES);
  });

  it("keeps malformed or cyclic package evidence fail-closed", () => {
    expect(
      classifyRootManifestChange("{", rootManifest()),
    ).toEqual(PUSH_GATE_SCOPES);
    expect(
      classifyRootManifestChange(
        rootManifest(),
        rootManifest({
          scripts: {
            "test:a": "pnpm run test:b",
            "test:b": "pnpm run test:a",
          },
        }),
      ),
    ).toEqual(PUSH_GATE_SCOPES);
  });

  it("keeps unknown tool families fail-closed", () => {
    expect(classifyChangedPaths(["tools/unregistered/build.mjs"])).toEqual(
      PUSH_GATE_SCOPES,
    );
  });

  it("keeps tooling and mobile web unions off Rust setup", () => {
    expect(verificationScopesRequireHeavyRuntime([])).toBe(false);
    expect(verificationScopesRequireHeavyRuntime(["tooling"])).toBe(false);
    expect(verificationScopesRequireHeavyRuntime(["qa-tooling"])).toBe(false);
    expect(verificationScopesRequireHeavyRuntime(["script-tests"])).toBe(false);
    expect(
      verificationScopesRequireHeavyRuntime(["mobile-web", "tooling"]),
    ).toBe(false);
    expect(verificationScopesRequireHeavyRuntime(["frontend"])).toBe(false);
    expect(
      verificationScopesRequireHeavyRuntime(["terminal-state-protocol"]),
    ).toBe(true);
    expect(verificationScopesRequireHeavyRuntime(["mobile-rust"])).toBe(true);
    expect(verificationScopesRequireHeavyRuntime(["desktop"])).toBe(true);
    expect(verificationScopesRequireHeavyRuntime(["unknown"])).toBe(true);
    expect(verificationScopesRequireHeavyRuntime(null)).toBe(true);
  });

  it("preflights root node_modules only for scopes that consume it", () => {
    expect(verificationScopesRequireRootNodeDependencies([])).toBe(false);
    expect(verificationScopesRequireRootNodeDependencies(["frontend"])).toBe(
      true,
    );
    expect(verificationScopesRequireRootNodeDependencies(["desktop"])).toBe(
      true,
    );
    expect(
      verificationScopesRequireRootNodeDependencies(["qa-tooling", "tooling"]),
    ).toBe(true);
    expect(
      verificationScopesRequireRootNodeDependencies(["script-tests"]),
    ).toBe(true);
    expect(verificationScopesRequireRootNodeDependencies(["hmux-core"])).toBe(
      false,
    );
    expect(verificationScopesRequireRootNodeDependencies(["mobile-web"])).toBe(
      false,
    );
    expect(verificationScopesRequireRootNodeDependencies(["mobile-rust"])).toBe(
      false,
    );
    expect(verificationScopesRequireRootNodeDependencies(["unknown"])).toBe(true);
    expect(verificationScopesRequireRootNodeDependencies(null)).toBe(true);
  });

  it("fails closed for executable or unknown files placed under docs", () => {
    expect(classifyChangedPaths(["docs/examples/run.mjs"])).toEqual(
      PUSH_GATE_SCOPES,
    );
    expect(classifyChangedPaths(["docs/publicity/run.mjs"])).toEqual(
      PUSH_GATE_SCOPES,
    );
    expect(classifyChangedPaths(["hmux/docs/probe.sh"])).toEqual(
      PUSH_GATE_SCOPES,
    );
    expect(classifyChangedPaths(["marketing-labs/run.mjs"])).toEqual(
      PUSH_GATE_SCOPES,
    );
    expect(
      classifyChangedPaths(["marketing-labs/experiments/results.json"]),
    ).toEqual(PUSH_GATE_SCOPES);
    expect(classifyChangedPaths(["marketing-labs/raw-account.png"])).toEqual(
      PUSH_GATE_SCOPES,
    );
  });

  it("expands unknown, shared, toolchain, gate, CI, and root manifests to all scopes", () => {
    for (const path of [
      "totally/new/path.xyz",
      "tools/release/publish.mjs",
      "src/contracts/generated/unknown-contract.ts",
      ".cargo/config.toml",
      "scripts/lib/ci-queue-wait.mjs",
      "scripts/lib/main-caches.mjs",
      "scripts/lib/main-merge-queue.mjs",
      "scripts/lib/package-manifest-script-impact.mjs",
      "scripts/lib/script-test-projects.mjs",
      "scripts/lib/script-test-graph-paths.mjs",
      "scripts/lib/push-gate-scope.mjs",
      "scripts/public-ci.mjs",
      "scripts/run-changed-script-tests.mjs",
      "scripts/run-push-gates.mjs",
      "scripts/stage-hmux-runtime.sh",
      ".github/workflows/ci.yml",
      "package.json",
      "pnpm-lock.yaml",
      "vitest.config.ts",
    ]) {
      expect(classifyChangedPaths([path]), path).toEqual(PUSH_GATE_SCOPES);
    }
  });

  it("returns no scopes for an empty diff and fails closed on invalid path input", () => {
    expect(classifyChangedPaths([])).toEqual([]);
    expect(classifyChangedPaths(null)).toEqual(PUSH_GATE_SCOPES);
    expect(classifyChangedPaths([""])).toEqual(PUSH_GATE_SCOPES);
    expect(classifyChangedPaths(["src/good.ts", "bad\0path"])).toEqual(PUSH_GATE_SCOPES);
  });

  it("uses a no-renames, NUL-delimited Git diff so rename endpoints are both classified", () => {
    expect(gitDiffNameOnlyArgs("base", "head")).toEqual([
      "diff",
      "--no-renames",
      "--name-only",
      "-z",
      "base..head",
      "--",
    ]);

    // With --no-renames Git emits a deletion and addition. The two endpoints
    // deliberately select both old and new consumers.
    expect(
      classifyNullDelimitedGitDiff(
        Buffer.from("src-tauri/src/old.rs\0mobile/src-tauri/src/new.rs\0"),
      ),
    ).toEqual(["desktop", "mobile-rust"]);
  });

  it("preserves special filename characters in NUL-delimited path input", () => {
    const output = Buffer.from(
      "src/file with spaces.ts\0src/file\nwith-newline.ts\0src/quote\"and\\slash.ts\0",
    );

    expect(parseNullDelimitedGitPaths(output)).toEqual([
      "src/file with spaces.ts",
      "src/file\nwith-newline.ts",
      "src/quote\"and\\slash.ts",
    ]);
    expect(classifyNullDelimitedGitDiff(output)).toEqual(["frontend"]);
  });

  it("treats a single emitted path as a deletion and malformed diff output as fail-closed", () => {
    expect(classifyNullDelimitedGitDiff(Buffer.from("mobile/src/deleted.ts\0"))).toEqual([
      "mobile-web",
    ]);
    expect(classifyNullDelimitedGitDiff(Buffer.from("src/not-terminated.ts"))).toEqual(
      PUSH_GATE_SCOPES,
    );
    expect(classifyNullDelimitedGitDiff(Uint8Array.from([0xff, 0]))).toEqual(PUSH_GATE_SCOPES);
  });
});

describe("the files that decide the checks (#2866)", () => {
  it("names the plan, what it accepts and the workflows that run it, nothing a change merely touches", () => {
    for (const path of [
      ".github/workflows/public-repository.yml",
      ".github/workflows/hosted-macos-turn.yml",
      "scripts/public-ci.mjs",
      "scripts/lib/push-gate-scope.mjs",
      "scripts/lib/main-merge-queue.mjs",
      "scripts/lib/script-test-projects.mjs",
    ]) {
      expect(decidesChecks(path), path).toBe(true);
    }
    for (const path of [".github/workflows/release.yml", "scripts/release-public.mjs", "src/app.ts", "README.md"]) {
      expect(decidesChecks(path), path).toBe(false);
    }
  });

  it("names every workflow the public workflow calls", () => {
    const workflow = fs.readFileSync(".github/workflows/public-repository.yml", "utf8");
    for (const [, called] of workflow.matchAll(/uses: \.\/(\.github\/workflows\/[\w.-]+\.yml)/g)) {
      expect(decidesChecks(called), called).toBe(true);
    }
  });
});

it.each(["cli/lib/first-prompt-words.json", "hmux/crates/hmux-cli/src/first_prompt_words.rs"])(
  "covers the shared first prompt input %s in every build that compiles it", (file) => {
    expect(classifyChangedPaths([file])).toEqual(expect.arrayContaining(["app-core", "hmux-core"]));
    for (const scope of ["app-core", "hmux-core"]) expect(suiteOwnsPath(scope, file)).toBe(true);
    const script = (name) => fs.readFileSync(new URL(name, import.meta.url), "utf8");
    expect(script("backend-runtime-inputs.txt").split("\n")).toContain(file);
    if (file.startsWith("cli/")) {
      for (const name of ["install-hmux.sh", "stage-hmux-remote-resources.sh"]) expect(script(name)).toContain(file);
    }
  });
