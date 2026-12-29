import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { ACTIVE_PROVIDER_IDS, PROVIDERS } from "../cli/lib/contracts/provider-catalog.mjs";
import { PERMISSION_OVERRIDE_MODES, permissionRefusal } from "../cli/lib/permission-override.mjs";
import { permissionProblem } from "../cli/lib/run-usage.mjs";
import { runChoices } from "../mobile/src/newAgentChoices.ts";
import { commandApprovalHint, providerLaunchPermissionOverrides, supportsNativeBypass, supportsSkipPermissions } from "../src/lib/agents/providerPermissions.ts";
import { providerCapabilities } from "../src/lib/settings/providerCapabilities.ts";
import modes from "../src/contracts/generated/providerPermissionModes.json" with { type: "json" };
import permissions from "../cli/lib/provider-permissions.json" with { type: "json" };

describe("permission choices projected from the adapter", () => {
  // The phone reads its language from the device's saved preferences.
  beforeAll(() => vi.stubGlobal("localStorage", { getItem: () => null }));
  afterAll(() => vi.unstubAllGlobals());

  it("requires a review for each new catalog entry", () => {
    expect(Object.keys(permissions).sort()).toEqual([...ACTIVE_PROVIDER_IDS].sort());
    expect([...Object.keys(modes), "charm", "kiro", "rovo-dev"].sort()).toEqual([...ACTIVE_PROVIDER_IDS].sort());
  });

  it.each(ACTIVE_PROVIDER_IDS)("%s agrees across Settings, Work, phone and CLI", (provider) => {
    const supported = modes[provider] ?? [];
    const overrides = Object.keys(PERMISSION_OVERRIDE_MODES).filter((key) => supported.includes(PERMISSION_OVERRIDE_MODES[key]));
    const policy = permissions[provider];
    const commandApproval = policy.commandApproval;
    const runsWithoutAsking = ["cline", "goose", "hermes", "kilocode", "oh-my-pi", "opencode", "pi"].includes(provider);
    expect(commandApproval === "does_not_ask").toBe(runsWithoutAsking);
    expect(commandApproval === "asks").toBe([
      "antigravity", "charm", "claude", "continue", "copilot", "cursor", "droid", "gemini", "grok", "kimi", "openclaude", "qwen-code",
    ].includes(provider));
    expect(["asks", "does_not_ask", "unknown"]).toContain(policy.commandApproval);
    expect(policy.overrides).toEqual(overrides);
    const appFlag = { charm: "--yolo", kiro: "--trust-all-tools" }[provider];
    if (!modes[provider]) expect(policy.skipArgument).toBe(appFlag);
    const capability = providerCapabilities(provider).find(({ key }) => key === "skipPermissions");
    expect(capability.supported).toBe(Boolean(appFlag) || supported.includes("skip_permissions"));
    expect(supportsNativeBypass(provider)).toBe(supported.includes("skip_permissions"));
    expect(supportsSkipPermissions(provider)).toBe(capability.supported);
    expect(permissionRefusal(provider, "bypass_approvals", "set") === null).toBe(capability.supported);
    expect(permissionRefusal(provider, "require_approvals", "set")).toBeNull();
    expect(permissionRefusal(provider, "require_approvals", "resume")).toBeNull();
    expect(Boolean(commandApprovalHint(provider))).toBe(runsWithoutAsking);
    expect(capability.detail).toBe(policy.skipArgument);
    expect(providerLaunchPermissionOverrides(provider)).toEqual(overrides);
    const choices = runChoices("permissions", { permissions: overrides, commandApproval }, provider);
    expect(choices.map((choice) => choice.change.permissionOverride)).toEqual([undefined, ...overrides]);
    const ordinary = choices.find((choice) => choice.change.permissionOverride === "require_approvals");
    if (ordinary) expect(ordinary.label).toBe(commandApproval === "asks" ? "Ask for approval" : "Provider rules");
    if (runsWithoutAsking) expect(ordinary.description).toContain(PROVIDERS[provider].label);
    for (const permissionOverride of Object.keys(PERMISSION_OVERRIDE_MODES)) {
      const refusal = permissionProblem({ provider, permissionOverride });
      const misleading = permissionOverride === "require_approvals" && commandApproval === "does_not_ask";
      expect(refusal === null).toBe(overrides.includes(permissionOverride) && !misleading);
      if (misleading) expect(refusal).toContain(PROVIDERS[provider].label);
      if (!modes[provider]) expect(refusal).toBe(`${PROVIDERS[provider].label} can be started only in the Dure app.`);
    }
    expect(permissionProblem({ provider })).toBeNull();
  });

  it("names the end of the service, not the mode, for a provider that shut down", () => {
    for (const permissionOverride of Object.keys(PERMISSION_OVERRIDE_MODES)) {
      expect(permissionProblem({ provider: "codebuff", permissionOverride }))
        .toBe("Codebuff shut down on December 1, 2026. Choose another agent.");
    }
  });
});
