import { describe, expect, it } from "vitest";
import { BackendTransportError } from "../cli/lib/backend-transport.mjs";
import {
  collectProviderLaunchDefaults,
  formatProviderLaunchDefaults,
  providerLaunchDefaultsCommand,
  providerLaunchDefaultsExitCode,
} from "../cli/lib/provider-launch-defaults.mjs";

const fingerprint = `sha256:${"d".repeat(64)}`;
const current = {
  schemaVersion: 1,
  revision: 4,
  defaults: {
    claude: { permissionMode: "require_approvals" },
  },
  fingerprint,
};

function profile(id, transport) {
  return {
    id,
    transport: { kind: transport },
    expected: {
      capabilities: [
        "provider_launch_defaults.get",
        "provider_launch_defaults.put",
      ],
    },
    deadlineMs: 2_500,
  };
}

function response(result, generation = "generation-1") {
  return {
    backend: { id: "backend-a", generation },
    result,
  };
}

describe("provider launch defaults CLI contract", () => {
  it("turns off a saved OpenCode bypass and explains the provider rules", async () => {
    const providerId = "opencode";
    const saved = { ...current, defaults: { opencode: { permissionMode: "bypass_approvals" } } };
    const idempotencyKey = "restore-provider-rules";
    const report = await collectProviderLaunchDefaults({
      action: "set", providerId, permissionMode: "require_approvals", idempotencyKey,
      backend: { profile: profile("local", "local") },
      requestBackend: async (_profile, { operation, body }) => {
        if (operation === "provider_launch_defaults.get") return response({ schemaVersion: 1, document: saved });
        expect(body.defaults.opencode.permissionMode).toBe("require_approvals");
        return response({ schemaVersion: 1, receipt: {
          schemaVersion: 1, idempotencyKey, expectedRevision: 4, disposition: "updated", updatedAtMs: 10,
          document: { ...saved, revision: 5, defaults: body.defaults, fingerprint: "sha256:" + "e".repeat(64) },
        } });
      },
    });
    expect(report.complete).toBe(true);
    const notice = "OpenCode runs commands without asking, unless you changed that in OpenCode.";
    expect(report.permissionNotices).toEqual({ opencode: notice });
    expect(formatProviderLaunchDefaults(report).split("\n")).toContain(notice);
  });

  it.each([
    [[], { cline: "Cline runs commands without asking, unless you changed that in Cline." }],
    [["agent_spawn.command_approval.v1"], undefined],
  ])("says that an older backend doesn't make Cline ask (capabilities %j)", async (capabilities, notices) => {
    const saved = { ...current, defaults: { cline: { permissionMode: "bypass_approvals" } } };
    const idempotencyKey = "cline-asks-again";
    const target = profile("local", "local");
    const report = await collectProviderLaunchDefaults({
      action: "set", providerId: "cline", permissionMode: "require_approvals", idempotencyKey,
      backend: { profile: { ...target, expected: { ...target.expected, capabilities } } },
      requestBackend: async (_profile, { operation, body }) => {
        if (operation === "provider_launch_defaults.get") return response({ schemaVersion: 1, document: saved });
        return response({ schemaVersion: 1, receipt: {
          schemaVersion: 1, idempotencyKey, expectedRevision: 4, disposition: "updated", updatedAtMs: 10,
          document: { ...saved, revision: 5, defaults: body.defaults, fingerprint: "sha256:" + "e".repeat(64) },
        } });
      },
    });
    expect(report.complete).toBe(true);
    expect(report.permissionNotices).toEqual(notices);
  });

  it("shows which saved bypass will fall back to provider rules without rewriting it", async () => {
    const bypass = { permissionMode: "bypass_approvals" };
    const document = { ...current, defaults: { droid: bypass, opencode: bypass, kiro: bypass, cline: bypass } };
    const report = await collectProviderLaunchDefaults({
      action: "get", backend: { profile: profile("local", "local") },
      requestBackend: async () => response({ schemaVersion: 1, document }),
    });
    expect(report.document).toEqual(document);
    expect(report.permissionNotices).toEqual({ droid: "Droid has no bypass_approvals mode." });
    expect(formatProviderLaunchDefaults(report).split("\n")).toEqual(expect.arrayContaining([
      "droid\tbypass_approvals\tDroid has no bypass_approvals mode.",
      "opencode\tbypass_approvals", "kiro\tbypass_approvals", "cline\tbypass_approvals",
    ]));
  });

  it.each([["goose", "bypass_approvals"], ["droid", "bypass_approvals"]])(
    "refuses a misleading default for %s before writing", async (providerId, permissionMode) => {
      const report = await collectProviderLaunchDefaults({ action: "set", providerId, permissionMode,
        idempotencyKey: "change-mode", backend: { profile: profile("local", "local") },
        requestBackend: () => { throw new Error("unexpected request"); } });
      expect(report.error.code).toBe("permission_mode_unsupported");
    },
  );

  it.each([
    ["local", "local"],
    ["ssh-a", "ssh"],
    ["hosted-a", "hosted"],
  ])("uses the same authority receipt through %s", async (id, transport) => {
    const calls = [];
    const report = await collectProviderLaunchDefaults({
      action: "get",
      backend: { profile: profile(id, transport) },
      requestBackend: async (_profile, request) => {
        calls.push(request);
        return response({ schemaVersion: 1, document: current });
      },
    });

    expect(report).toMatchObject({
      complete: true,
      source: { profileId: id, transport },
      document: current,
    });
    expect(calls).toEqual([
      {
        operation: "provider_launch_defaults.get",
        requiredCapabilities: ["provider_launch_defaults.get"],
        body: { schemaVersion: 1 },
      },
    ]);
    expect(providerLaunchDefaultsExitCode(report)).toBe(0);
  });

  it("updates the whole document with strict CAS and fences one backend generation", async () => {
    const calls = [];
    const updated = {
      schemaVersion: 1,
      revision: 5,
      defaults: {
        claude: { permissionMode: "require_approvals" },
        codex: { permissionMode: "bypass_approvals" },
      },
      fingerprint: `sha256:${"e".repeat(64)}`,
    };
    const report = await collectProviderLaunchDefaults({
      action: "set",
      providerId: "codex",
      permissionMode: "bypass_approvals",
      idempotencyKey: "provider-defaults-cli-1",
      backend: { profile: profile("ssh-a", "ssh") },
      requestBackend: async (_profile, request) => {
        calls.push(request);
        if (request.operation === "provider_launch_defaults.get") {
          return response({ schemaVersion: 1, document: current });
        }
        return response({
          schemaVersion: 1,
          receipt: {
            schemaVersion: 1,
            idempotencyKey: "provider-defaults-cli-1",
            expectedRevision: 4,
            disposition: "updated",
            document: updated,
            updatedAtMs: 10,
          },
        });
      },
    });

    expect(report).toMatchObject({ complete: true, document: updated });
    expect(calls[1]).toEqual({
      operation: "provider_launch_defaults.put",
      requiredCapabilities: ["provider_launch_defaults.put"],
      body: {
        schemaVersion: 1,
        idempotencyKey: "provider-defaults-cli-1",
        expectedRevision: 4,
        defaults: updated.defaults,
      },
    });
  });

  it("rejects an exact write receipt that changes a sibling provider", async () => {
    const report = await collectProviderLaunchDefaults({
      action: "set",
      providerId: "codex",
      permissionMode: "bypass_approvals",
      idempotencyKey: "provider-defaults-cli-binding",
      backend: { profile: profile("hosted-a", "hosted") },
      requestBackend: async (_profile, request) =>
        request.operation === "provider_launch_defaults.get"
          ? response({ schemaVersion: 1, document: current })
          : response({
              schemaVersion: 1,
              receipt: {
                schemaVersion: 1,
                idempotencyKey: "provider-defaults-cli-binding",
                expectedRevision: 4,
                disposition: "updated",
                document: {
                  schemaVersion: 1,
                  revision: 5,
                  defaults: {
                    claude: { permissionMode: "bypass_approvals" },
                    codex: { permissionMode: "bypass_approvals" },
                  },
                  fingerprint: `sha256:${"e".repeat(64)}`,
                },
                updatedAtMs: 10,
              },
            }),
    });

    expect(report).toMatchObject({
      complete: false,
      error: { code: "provider_launch_defaults_payload_invalid" },
    });
  });

  it("reports a typed conflict when a concurrent put-if-absent winner preserves another value", async () => {
    const empty = {
      schemaVersion: 1,
      revision: 0,
      defaults: {},
      fingerprint: `sha256:${"0".repeat(64)}`,
    };
    const winner = {
      schemaVersion: 1,
      revision: 1,
      defaults: { codex: { permissionMode: "require_approvals" } },
      fingerprint,
    };
    const report = await collectProviderLaunchDefaults({
      action: "set",
      providerId: "codex",
      permissionMode: "bypass_approvals",
      idempotencyKey: "provider-defaults-cli-race",
      backend: { profile: profile("local", "local") },
      requestBackend: async (_profile, request) =>
        request.operation === "provider_launch_defaults.get"
          ? response({ schemaVersion: 1, document: empty })
          : response({
              schemaVersion: 1,
              receipt: {
                schemaVersion: 1,
                idempotencyKey: "provider-defaults-cli-race",
                expectedRevision: 0,
                disposition: "preserved_existing",
                document: winner,
                updatedAtMs: 10,
              },
            }),
    });

    expect(report).toMatchObject({
      complete: false,
      error: { code: "provider_launch_defaults_revision_conflict" },
    });
  });

  it("preserves typed backend failures without falling back to another mode", async () => {
    const report = await collectProviderLaunchDefaults({
      action: "get",
      backend: { profile: profile("hosted-a", "hosted") },
      requestBackend: async () => {
        throw new BackendTransportError("backend_transport_remote_error", {
          details: { code: "provider_launch_defaults_malformed" },
        });
      },
    });

    expect(report).toMatchObject({
      complete: false,
      error: {
        code: "backend_transport_remote_error",
        remoteCode: "provider_launch_defaults_malformed",
      },
    });
    expect(report).not.toHaveProperty("document");
    expect(providerLaunchDefaultsExitCode(report)).toBe(2);
  });

  describe("launch features", () => {
    const FEATURES = "provider_launch_defaults.features.v1";
    const withFeatures = (id, transport) => {
      const selected = profile(id, transport);
      selected.expected.capabilities.push(FEATURES);
      return selected;
    };
    const codeModeOn = {
      schemaVersion: 2,
      revision: 5,
      defaults: {
        claude: {
          permissionMode: "require_approvals",
          features: ["experimental_code_mode"],
        },
      },
      fingerprint: `sha256:${"f".repeat(64)}`,
    };
    const writer = (calls, written, readDocument = current) =>
      async (_profile, request) => {
        calls.push(request);
        if (request.operation === "provider_launch_defaults.get") {
          return response({ schemaVersion: 1, document: readDocument });
        }
        return response({
          schemaVersion: 1,
          receipt: {
            schemaVersion: request.body.schemaVersion,
            idempotencyKey: request.body.idempotencyKey,
            expectedRevision: readDocument.revision,
            disposition: "updated",
            document: written,
            updatedAtMs: 10,
          },
        });
      };

    it("reads them in version 2 from a backend that has them", async () => {
      const calls = [];
      const report = await collectProviderLaunchDefaults({
        action: "get",
        backend: { profile: withFeatures("ssh-a", "ssh") },
        requestBackend: async (_profile, request) => {
          calls.push(request);
          return response({ schemaVersion: 1, document: codeModeOn });
        },
      });
      expect(report).toMatchObject({ complete: true, document: codeModeOn });
      expect(calls[0]).toEqual({
        operation: "provider_launch_defaults.get",
        requiredCapabilities: ["provider_launch_defaults.get", FEATURES],
        body: { schemaVersion: 2 },
      });
      expect(formatProviderLaunchDefaults(report)).toBe(
        "revision\t5\nclaude\trequire_approvals\texperimental_code_mode",
      );
    });

    it("turns one on for a backend by its ID and keeps the permission mode", async () => {
      const calls = [];
      const report = await collectProviderLaunchDefaults({
        action: "feature",
        providerId: "claude",
        feature: "experimental_code_mode",
        enabled: true,
        idempotencyKey: "provider-defaults-cli-2",
        backend: { profile: withFeatures("ssh-a", "ssh") },
        requestBackend: writer(calls, codeModeOn),
      });
      expect(report).toMatchObject({ complete: true, document: codeModeOn });
      expect(calls[1]).toEqual({
        operation: "provider_launch_defaults.put",
        requiredCapabilities: ["provider_launch_defaults.put", FEATURES],
        body: {
          schemaVersion: 2,
          idempotencyKey: "provider-defaults-cli-2",
          expectedRevision: 4,
          defaults: codeModeOn.defaults,
        },
      });
    });

    it("keeps a provider's features when its permission mode changes", async () => {
      const calls = [];
      const bypass = {
        ...codeModeOn,
        revision: 6,
        defaults: {
          claude: {
            permissionMode: "bypass_approvals",
            features: ["experimental_code_mode"],
          },
        },
      };
      const report = await collectProviderLaunchDefaults({
        action: "set",
        providerId: "claude",
        permissionMode: "bypass_approvals",
        idempotencyKey: "provider-defaults-cli-3",
        backend: { profile: withFeatures("local", "local") },
        requestBackend: writer(calls, bypass, codeModeOn),
      });
      expect(report).toMatchObject({ complete: true, document: bypass });
      expect(calls[1].body.defaults).toEqual(bypass.defaults);
    });

    it("refuses a backend that predates them by name, before any request", async () => {
      const calls = [];
      const report = await collectProviderLaunchDefaults({
        action: "feature",
        providerId: "claude",
        feature: "experimental_code_mode",
        enabled: true,
        idempotencyKey: "provider-defaults-cli-4",
        backend: { profile: profile("old-box", "ssh") },
        requestBackend: async (_profile, request) => {
          calls.push(request);
          throw new Error("no request expected");
        },
      });
      expect(report).toMatchObject({
        complete: false,
        error: {
          code: "backend_capability_unsupported",
          profileId: "old-box",
          details: { capability: FEATURES },
        },
      });
      expect(calls).toEqual([]);
      expect(providerLaunchDefaultsExitCode(report)).toBe(2);
      expect(formatProviderLaunchDefaults(report)).toBe(
        "Provider launch defaults unavailable on old-box: backend_capability_unsupported\n" +
          "The selected backend can't turn on provider launch features. Update Dure on that host, then run `dure backend activate` there (its agents keep running, and Chats keep their turn and the commands they started).",
      );
    });

    it("turns the last one off without leaving an empty list, and writes nothing for no change", async () => {
      const calls = [];
      const off = {
        schemaVersion: 1,
        revision: 6,
        defaults: { claude: { permissionMode: "require_approvals" } },
        fingerprint,
      };
      const turnOff = (readDocument) =>
        collectProviderLaunchDefaults({
          action: "feature",
          providerId: "claude",
          feature: "experimental_code_mode",
          enabled: false,
          idempotencyKey: "provider-defaults-cli-5",
          backend: { profile: withFeatures("local", "local") },
          requestBackend: writer(calls, off, readDocument),
        });
      expect(await turnOff(codeModeOn)).toMatchObject({ complete: true, document: off });
      expect(calls[1].body.defaults).toEqual({
        claude: { permissionMode: "require_approvals" },
      });
      calls.length = 0;
      expect(await turnOff(off)).toMatchObject({ complete: true, document: off });
      expect(calls.map((call) => call.operation)).toEqual([
        "provider_launch_defaults.get",
      ]);
    });

    it("refuses a version 1 receipt for a version 2 write", async () => {
      const report = await collectProviderLaunchDefaults({
        action: "feature",
        providerId: "claude",
        feature: "experimental_code_mode",
        enabled: true,
        idempotencyKey: "provider-defaults-cli-6",
        backend: { profile: withFeatures("local", "local") },
        requestBackend: async (_profile, request) =>
          request.operation === "provider_launch_defaults.get"
            ? response({ schemaVersion: 1, document: current })
            : response({
                schemaVersion: 1,
                receipt: {
                  schemaVersion: 1,
                  idempotencyKey: "provider-defaults-cli-6",
                  expectedRevision: 4,
                  disposition: "updated",
                  document: codeModeOn,
                  updatedAtMs: 10,
                },
              }),
      });
      expect(report).toMatchObject({
        complete: false,
        error: { code: "provider_launch_defaults_payload_invalid" },
      });
    });

    it("reports a conflict when a first write's winner kept other features", async () => {
      const empty = { schemaVersion: 1, revision: 0, defaults: {}, fingerprint };
      const winner = {
        ...codeModeOn,
        revision: 1,
        defaults: { claude: { permissionMode: "require_approvals" } },
        schemaVersion: 1,
      };
      const report = await collectProviderLaunchDefaults({
        action: "feature",
        providerId: "claude",
        feature: "experimental_code_mode",
        enabled: true,
        idempotencyKey: "provider-defaults-cli-7",
        backend: { profile: withFeatures("local", "local") },
        requestBackend: async (_profile, request) =>
          request.operation === "provider_launch_defaults.get"
            ? response({ schemaVersion: 1, document: empty })
            : response({
                schemaVersion: 1,
                receipt: {
                  schemaVersion: 2,
                  idempotencyKey: "provider-defaults-cli-7",
                  expectedRevision: 0,
                  disposition: "preserved_existing",
                  document: winner,
                  updatedAtMs: 10,
                },
              }),
      });
      expect(report).toMatchObject({
        complete: false,
        error: { code: "provider_launch_defaults_revision_conflict" },
      });
    });

    it("rejects features in a document a version 1 reader asked for", async () => {
      const report = await collectProviderLaunchDefaults({
        action: "get",
        backend: { profile: profile("local", "local") },
        requestBackend: async () =>
          response({ schemaVersion: 1, document: codeModeOn }),
      });
      expect(report).toMatchObject({
        complete: false,
        error: { code: "provider_launch_defaults_payload_invalid" },
      });
    });

    it("reads the command line", () => {
      expect(providerLaunchDefaultsCommand("get", ["get"])).toEqual({ action: "get" });
      expect(
        providerLaunchDefaultsCommand("feature", [
          "feature",
          "claude",
          "experimental_code_mode",
          "off",
        ]),
      ).toEqual({
        action: "feature",
        providerId: "claude",
        feature: "experimental_code_mode",
        enabled: false,
      });
      expect(
        providerLaunchDefaultsCommand("set", ["set", "claude", "bypass_approvals"]),
      ).toEqual({
        action: "set",
        providerId: "claude",
        permissionMode: "bypass_approvals",
      });
      expect(
        providerLaunchDefaultsCommand("feature", ["feature", "claude", "x", "maybe"]),
      ).toBeNull();
      expect(providerLaunchDefaultsCommand("get", ["get", "extra"])).toBeNull();
    });
  });
});
