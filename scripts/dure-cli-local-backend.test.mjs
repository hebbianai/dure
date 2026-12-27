import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { localEndpoint, nodeProgram, program, windows } from "./lib/dure-cli-local-backend-fixture.mjs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  CONTROL_PLANE_BUILD_ID,
  PREVIOUS_CONTROL_PLANE_BUILD_ID,
} from "../cli/lib/control-plane-contract.mjs";
import {
  defaultHmuxDiscoveryRoot,
  resolveHmuxToolchainIdentity,
  selectBackendProfileForRequest,
} from "../cli/lib/local-backend.mjs";
import {
  activateStagedTarget,
  ensureLocalBackendReplacementIntent,
  replacementIntentForDescriptor,
} from "../cli/lib/local-backend-replacement.mjs";
import {
  identityFileAuth,
  sshBackendProfile,
} from "./lib/dure-cli-ssh-fixture.mjs";

const temporaryRoots = [];

afterEach(() => {
  for (const root of temporaryRoots.splice(0)) {
    rmSync(root, { recursive: true, force: true });
  }
});

function temporaryRoot() {
  const root = mkdtempSync(join(tmpdir(), "dure-local-backend-selection-"));
  temporaryRoots.push(root);
  return root;
}

function hmuxToolchainIdentity(root) {
  return {
    executablePath: join(root, "hmux"),
    executableDevice: "1",
    executableInode: "2",
    executableSize: "3",
    executableModified: "4:5",
    executableSha256: "a".repeat(64),
    runtimeExecutablePath: join(root, "hmux-runtime"),
    runtimeExecutableDevice: "8",
    runtimeExecutableInode: "9",
    runtimeExecutableSize: "10",
    runtimeExecutableModified: "11:12",
    runtimeExecutableSha256: "b".repeat(64),
    discoveryRoot: join(root, "hmux-discovery"),
    discoveryDevice: "6",
    discoveryInode: "7",
  };
}

function catalog(root) {
  return {
    schemaVersion: 1,
    kind: "dure.backend_profiles",
    profiles: [
      {
        id: "local",
        default: true,
        transport: {
          kind: "local",
          endpoint: localEndpoint(join(root, "backend/control-plane.sock"), "local-v1-11111111111111111111111111111111", root),
        },
        auth: { kind: "peer" },
        trust: { kind: "local_peer" },
        expected: {
          backendId: "dure-local",
          generation: "local-v1-11111111111111111111111111111111",
          protocol: {
            minimum: { major: 1, minor: 0 },
            maximum: { major: 1, minor: 0 },
          },
          capabilities: [
            "agent_checkpoint.binding.ensure",
            "agent_runtime.hibernate",
            "agent_runtime.inspect",
            "agent_runtime.stop",
            "client_view.authority.read",
            "client_view.generation.advance",
            "client_view.read",
            "client_view.write",
            "projects.list",
            "projects.show",
            "sessions.list",
            "sessions.show",
            "workflow.delegate_once",
            "workflow.delegate_once.complete",
            "workflow.delegate_once.show",
          ],
        },
        deadlineMs: 10_000,
      },
      sshBackendProfile({
        id: "remote",
        user: "runner",
        endpointPort: 4317,
        auth: identityFileAuth("remote"),
        capabilities: ["agent_runtime.inspect", "agent_runtime.stop"],
      }),
    ],
  };
}

function fixture() {
  const root = temporaryRoot();
  mkdirSync(root, { recursive: true, mode: 0o700 });
  const config = join(root, "backend-profiles.json");
  writeFileSync(config, JSON.stringify(catalog(root)), { mode: 0o600 });
  return {
    environment: {
      DURE_CONTROL_PLANE_BIN: join(root, "missing-control-plane"),
      DURE_HOME: root,
    },
    root,
  };
}

// The checkpoint command retired 2026-08-27; the profile selection it
// exercised is the generic request path other commands still share.
describe("backend profile selection", () => {
  it("binds the Hmux writer to the canonical Dure home", () => {
    const home = join(temporaryRoot(), "dure");
    expect(
      defaultHmuxDiscoveryRoot({
        DURE_HOME: home,
        HOME: "/ambient/home",
        XDG_STATE_HOME: "/ambient/state",
      }),
    ).toBe(join(home, "state", "hmux-hosts"));
    expect(defaultHmuxDiscoveryRoot({ HOME: "/isolated/home" })).toBe(
      join(windows ? homedir() : "/isolated/home", ".dure", "state", "hmux-hosts"),
    );
  });

  it("binds distinct Hmux CLI and runtime identities with a canonical discovery root", () => {
    const root = temporaryRoot();
    const executable = join(root, program("hmux"));
    const runtimeExecutable = join(root, program("hmux-runtime"));
    writeFileSync(executable, "query fixture", { mode: 0o700 });
    writeFileSync(runtimeExecutable, "runtime fixture", { mode: 0o700 });
    const dureHome = join(root, "dure");

    const identity = resolveHmuxToolchainIdentity({
      DURE_HMUX_BIN: executable,
      DURE_HOME: dureHome,
      HOME: join(root, "ambient-home"),
      PATH: "",
    });

    expect(identity.discoveryRoot).toBe(
      realpathSync.native(join(dureHome, "state/hmux-hosts")),
    );
    expect(identity.executablePath).toBe(realpathSync.native(executable));
    expect(identity.runtimeExecutablePath).toBe(
      realpathSync.native(runtimeExecutable),
    );
    expect(existsSync(identity.discoveryRoot)).toBe(true);
    expect(() =>
      resolveHmuxToolchainIdentity({
        DURE_HMUX_BIN: executable,
        DURE_HMUX_RUNTIME_BIN: join(root, "missing-runtime"),
        DURE_HOME: dureHome,
        PATH: "",
      }),
    ).toThrow(
      expect.objectContaining({
        code: "local_backend_hmux_runtime_executable_invalid",
      }),
    );

    const explicit = join(root, "exact-discovery");
    mkdirSync(explicit, { mode: 0o700 });
    expect(
      resolveHmuxToolchainIdentity({
        DURE_HMUX_BIN: executable,
        DURE_HMUX_RUNTIME_BIN: runtimeExecutable,
        DURE_HOME: join(root, "decoy-dure"),
        HMUX_DISCOVERY_ROOT: explicit,
        PATH: "",
      }).discoveryRoot,
    ).toBe(realpathSync.native(explicit));
    expect(() =>
      resolveHmuxToolchainIdentity({
        DURE_HMUX_BIN: executable,
        DURE_HMUX_RUNTIME_BIN: runtimeExecutable,
        DURE_HOME: dureHome,
        HMUX_DISCOVERY_ROOT: "",
        PATH: "",
      }),
    ).toThrow(
      expect.objectContaining({
        code: "local_backend_hmux_discovery_root_invalid",
      }),
    );
  });

  it("does not bootstrap a broken local backend for an explicit remote profile", async () => {
    const { environment, root } = fixture();
    const selection = await selectBackendProfileForRequest({
      cliScriptPath: join(root, "dure.mjs"),
      environment,
      explicitId: "remote",
    });

    expect(selection.profile.id).toBe("remote");
    expect(selection.managedLocal).toBe(false);
    if (windows) expect(readdirSync(join(root, "backend"))).toEqual(["local-names"]);
    else expect(existsSync(join(root, "backend"))).toBe(false);
  });

  it("keeps an environment-selected remote profile independent from local", async () => {
    const { environment, root } = fixture();
    const selection = await selectBackendProfileForRequest({
      cliScriptPath: join(root, "dure.mjs"),
      environment: { ...environment, DURE_BACKEND_PROFILE: "remote" },
    });

    expect(selection.profile.id).toBe("remote");
    expect(selection.managedLocal).toBe(false);
    if (windows) expect(readdirSync(join(root, "backend"))).toEqual(["local-names"]);
    else expect(existsSync(join(root, "backend"))).toBe(false);
  });

  it("persists one exact successor per source generation", () => {
    const root = temporaryRoot();
    mkdirSync(join(root, "backend"), { mode: 0o700 });
    const sourceGeneration = "local-v1-11111111111111111111111111111111";
    const sourceDescriptor = {
      generation: sourceGeneration,
      buildId: PREVIOUS_CONTROL_PLANE_BUILD_ID,
    };
    const targetHmuxIdentity = hmuxToolchainIdentity(root);
    const targetControlPlaneIdentity = {
      executablePath: join(root, "dure-control-plane"),
      executableDevice: "8",
      executableInode: "9",
      executableSize: "10",
      executableModified: "11:12",
      executableSha256: "c".repeat(64),
    };
    const first = ensureLocalBackendReplacementIntent({
      root,
      sourceDescriptor,
      sourceGeneration,
      targetBuildId: CONTROL_PLANE_BUILD_ID,
      targetControlPlaneIdentity,
      targetHmuxIdentity,
      now: () => 10,
    });
    const repeated = ensureLocalBackendReplacementIntent({
      root,
      sourceDescriptor,
      sourceGeneration,
      targetBuildId: CONTROL_PLANE_BUILD_ID,
      targetControlPlaneIdentity,
      targetHmuxIdentity,
      now: () => 20,
    });

    expect(repeated).toEqual(first);
    expect(first.createdAtMs).toBe(10);
    expect(
      existsSync(
        join(root, "backend", "replacement-intents", `${sourceGeneration}.json`),
      ),
    ).toBe(true);
  });

  // Two updates at the same moment, or one after another that never switched.
  it("gives way to the update that runs, unless it is for an older Dure", () => {
    const root = temporaryRoot();
    mkdirSync(join(root, "backend"), { mode: 0o700 });
    const source = { generation: "local-v1-11111111111111111111111111111111", buildId: CONTROL_PLANE_BUILD_ID };
    const path = join(root, "backend", "replacement-intents", `${source.generation}.json`);
    // Whether a process serves the generation an intent names.
    const answering = (name, status) => {
      const executable = join(root, program(name));
      const environment = { ...process.env };
      nodeProgram(executable, 'process.exit(process.argv[2] === "await-generation-stopped" ? ' + status + ' : 64);', environment);
      return { executable, environment };
    };
    const runs = answering("runs", 1);
    const stopped = answering("stopped", 0);
    const intent = (release, { executable, environment }, now = Date.now()) => {
      const bin = join(root, "versions", release, "bin");
      mkdirSync(bin, { recursive: true });
      writeFileSync(join(bin, "dure-control-plane"), "");
      writeFileSync(join(bin, "..", "install.json"), JSON.stringify({
        schemaVersion: 3, buildId: release, packageVersion: release, command: "dure",
        bundle: { app: { schemaVersion: 1, channel: "stable" } },
      }));
      return ensureLocalBackendReplacementIntent({
        root, executable, environment, sourceDescriptor: source, sourceGeneration: source.generation, now: () => now,
        targetBuildId: CONTROL_PLANE_BUILD_ID,
        targetControlPlaneIdentity: {
          executablePath: join(bin, "dure-control-plane"), executableDevice: "8", executableInode: "9",
          executableSize: "10", executableModified: "11:12", executableSha256: "c".repeat(64),
        },
        targetHmuxIdentity: hmuxToolchainIdentity(root),
      });
    };
    const recorded = () => JSON.parse(readFileSync(path, "utf8"));

    const first = intent("0.2.10", runs);
    expect(() => intent("0.2.9", runs)).toThrowError(expect.objectContaining({ code: "recovering" }));
    expect(recorded()).toEqual(first);
    const newer = intent("0.2.11", runs);
    expect(recorded()).toEqual(newer);
    expect(newer.target.generation).not.toBe(first.target.generation);
    // Its new backend may not hold its lock yet right after the intent.
    expect(() => intent("0.2.9", stopped)).toThrowError(expect.objectContaining({ code: "recovering" }));
    // Its update ended before the switch, and nothing can be read of another.
    if (windows) {
      expect(() => intent("0.2.9", stopped, newer.createdAtMs + 19_999))
        .toThrowError(expect.objectContaining({ code: "recovering" }));
    }
    expect(recorded()).not.toEqual(intent("0.2.9", stopped, newer.createdAtMs + (windows ? 20_000 : 15_000)));
    writeFileSync(path, "{", { mode: 0o600 });
    expect(intent("0.2.10", runs).target).toEqual(first.target);
    expect(readdirSync(join(root, "backend", "replacement-intents"))).toEqual([`${source.generation}.json`]);
  });

  it("rejects a downgrade or ambiguous same-sequence build before creating replacement state", () => {
    const root = temporaryRoot();
    mkdirSync(join(root, "backend"), { mode: 0o700 });
    const sourceGeneration = "local-v1-11111111111111111111111111111111";

    for (const [sourceBuildId, targetBuildId] of [
      [
        "dure-control-plane/v29-replacement-direction-fence",
        "dure-control-plane/v28-schedule-retention",
      ],
      [
        "dure-control-plane/v29-replacement-direction-fence",
        "dure-control-plane/v29-divergent-build",
      ],
      [CONTROL_PLANE_BUILD_ID, "dure-control-plane/v115-browser-workspace-paths"],
    ]) {
      expect(() =>
        ensureLocalBackendReplacementIntent({
          root,
          sourceDescriptor: {
            generation: sourceGeneration,
            buildId: sourceBuildId,
          },
          sourceGeneration,
          targetBuildId,
          targetControlPlaneIdentity: {
            executablePath: join(root, "dure-control-plane"),
            executableDevice: "8",
            executableInode: "9",
            executableSize: "10",
            executableModified: "11:12",
            executableSha256: "c".repeat(64),
          },
          targetHmuxIdentity: hmuxToolchainIdentity(root),
        }),
      ).toThrowError(
        expect.objectContaining({ code: "local_backend_replacement_downgrade" }),
      );
    }
    expect(existsSync(join(root, "backend", "replacement-intents"))).toBe(
      false,
    );
  });

  it("does not adopt a target descriptor without its exact persisted intent", () => {
    const root = temporaryRoot();
    mkdirSync(join(root, "backend"), { mode: 0o700 });
    const targetHmuxIdentity = hmuxToolchainIdentity(root);
    const targetControlPlaneIdentity = {
      executablePath: join(root, "dure-control-plane"),
      executableDevice: "8",
      executableInode: "9",
      executableSize: "10",
      executableModified: "11:12",
      executableSha256: "c".repeat(64),
    };
    const arbitraryDescriptor = {
      generation: "local-v1-22222222222222222222222222222222",
      buildId: "dure-control-plane/v4-sessions",
      hmuxExecutablePath: targetHmuxIdentity.executablePath,
      hmuxExecutableDevice: targetHmuxIdentity.executableDevice,
      hmuxExecutableInode: targetHmuxIdentity.executableInode,
      hmuxExecutableSize: targetHmuxIdentity.executableSize,
      hmuxExecutableModified: targetHmuxIdentity.executableModified,
      hmuxExecutableSha256: targetHmuxIdentity.executableSha256,
      hmuxRuntimeExecutablePath: targetHmuxIdentity.runtimeExecutablePath,
      hmuxRuntimeExecutableDevice: targetHmuxIdentity.runtimeExecutableDevice,
      hmuxRuntimeExecutableInode: targetHmuxIdentity.runtimeExecutableInode,
      hmuxRuntimeExecutableSize: targetHmuxIdentity.runtimeExecutableSize,
      hmuxRuntimeExecutableModified:
        targetHmuxIdentity.runtimeExecutableModified,
      hmuxRuntimeExecutableSha256: targetHmuxIdentity.runtimeExecutableSha256,
      hmuxDiscoveryRoot: targetHmuxIdentity.discoveryRoot,
      hmuxDiscoveryDevice: targetHmuxIdentity.discoveryDevice,
      hmuxDiscoveryInode: targetHmuxIdentity.discoveryInode,
    };

    expect(
      replacementIntentForDescriptor({
        root,
        sourceGeneration: "local-v1-11111111111111111111111111111111",
        targetDescriptor: arbitraryDescriptor,
        targetBuildId: "dure-control-plane/v4-sessions",
        targetControlPlaneIdentity,
        targetHmuxIdentity,
      }),
    ).toBeNull();

    const intent = ensureLocalBackendReplacementIntent({
      root,
      sourceDescriptor: {
        generation: "local-v1-11111111111111111111111111111111",
        buildId: "dure-control-plane/v3-exact-observe",
      },
      sourceGeneration: "local-v1-11111111111111111111111111111111",
      targetBuildId: "dure-control-plane/v4-sessions",
      targetControlPlaneIdentity,
      targetHmuxIdentity,
    });
    const named = {
      root,
      sourceGeneration: intent.source.generation,
      targetBuildId: intent.target.buildId,
      targetControlPlaneIdentity,
      targetHmuxIdentity,
    };
    const staged = { ...arbitraryDescriptor, generation: intent.target.generation };
    expect(replacementIntentForDescriptor({ ...named, targetDescriptor: staged })).toEqual(intent);
    expect(replacementIntentForDescriptor({
      ...named, targetDescriptor: { ...staged, hmuxRuntimeExecutableSha256: "d".repeat(64) },
    })).toBeNull();

    // After a remount changes only mount-assigned device numbers (#1999):
    // a stopped descriptor matches its journaled intent while a running one
    // keeps its exact check, and retrying ensureLocalBackendReplacementIntent
    // converges on the same target generation with updated device numbers.
    const remountedControlPlane = { ...targetControlPlaneIdentity, executableDevice: "88" };
    const remountedHmux = {
      ...targetHmuxIdentity,
      executableDevice: "99",
      runtimeExecutableDevice: "100",
      discoveryDevice: "101",
    };
    const remountedDescriptor = {
      ...staged,
      controlPlaneIdentity: remountedControlPlane,
      hmuxExecutableDevice: remountedHmux.executableDevice,
      hmuxRuntimeExecutableDevice: remountedHmux.runtimeExecutableDevice,
      hmuxDiscoveryDevice: remountedHmux.discoveryDevice,
    };
    expect(replacementIntentForDescriptor({
      ...named,
      targetControlPlaneIdentity: remountedControlPlane,
      targetHmuxIdentity: remountedHmux,
      targetDescriptor: remountedDescriptor,
      running: true,
    })).toBeNull();
    expect(replacementIntentForDescriptor({
      ...named,
      targetControlPlaneIdentity: remountedControlPlane,
      targetHmuxIdentity: remountedHmux,
      targetDescriptor: remountedDescriptor,
      running: false,
    })).toEqual(intent);

    expect(replacementIntentForDescriptor({
      ...named,
      targetControlPlaneIdentity: remountedControlPlane,
      targetHmuxIdentity: remountedHmux,
      targetDescriptor: { ...remountedDescriptor, hmuxRuntimeExecutableSha256: "d".repeat(64) },
      running: false,
    })).toBeNull();

    const executable = join(root, program("fake-generation-lock"));
    const environment = { ...process.env };
    const retry = () => ensureLocalBackendReplacementIntent({
      root,
      sourceDescriptor: {
        generation: named.sourceGeneration,
        buildId: "dure-control-plane/v3-exact-observe",
      },
      sourceGeneration: named.sourceGeneration,
      targetBuildId: named.targetBuildId,
      targetControlPlaneIdentity: remountedControlPlane,
      targetHmuxIdentity: remountedHmux,
      executable, environment,
    });
    nodeProgram(executable, "process.exit(1);", environment);
    expect(retry).toThrowError(expect.objectContaining({ code: "recovering" }));
    expect(replacementIntentForDescriptor({ ...named, targetDescriptor: staged })).toEqual(intent);
    nodeProgram(executable, "process.exit(0);", environment);
    const retried = retry();
    expect(retried.target.generation).toBe(intent.target.generation);
    expect(retried.target.controlPlaneIdentity.executableDevice).toBe("88");
    expect(retried.target.hmuxIdentity.discoveryDevice).toBe("101");
  });
});

describe("replacement control plane commands", () => {
  const intent = {
    source: { generation: "local-v1-11111111111111111111111111111111" },
    target: { generation: "local-v1-22222222222222222222222222222222" },
  };

  /** A control plane that records its arguments and exits with `status`. */
  function activate(root, status, requireSourceStopped) {
    const executable = join(root, program("dure-control-plane"));
    const environment = { ...process.env };
    nodeProgram(executable, `
      require("node:fs").writeFileSync(${JSON.stringify(join(root, "arguments"))}, process.argv.slice(2).join("\\n"));
      process.exit(${status});
    `, environment);
    activateStagedTarget({
      executable,
      root,
      intent,
      requireSourceStopped,
      environment,
    });
    return readFileSync(join(root, "arguments"), "utf8").trim().split("\n");
  }

  it("asks the control plane to switch only once a source that did not answer is gone", () => {
    const root = temporaryRoot();
    const handover = [
      "activate-staged",
      "--home",
      root,
      "--source-generation",
      intent.source.generation,
      "--target-generation",
      intent.target.generation,
    ];

    expect(activate(root, 0, false)).toEqual(handover);
    expect(activate(root, 0, true)).toEqual([
      ...handover,
      "--require-source-stopped",
    ]);
  });

  // The status the control plane exits with while the source still runs.
  const generationRunning = JSON.parse(
    readFileSync(
      new URL("../cli/lib/service-generation-running-status.json", import.meta.url),
      "utf8",
    ),
  );

  it("leaves the source in place as recovering when the control plane refuses", () => {
    const root = temporaryRoot();

    expect(() => activate(root, generationRunning, true)).toThrowError(
      expect.objectContaining({
        code: "recovering",
        message: expect.stringContaining("`dure backend previous` shows it"),
      }),
    );
    // Any other failure doesn't blame the older backend.
    expect(() => activate(root, 1, true)).toThrowError(
      expect.objectContaining({
        code: "recovering",
        message: expect.not.stringContaining("dure backend previous"),
      }),
    );
  });
});
