import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { PROVIDER_IDS, PROVIDERS } from "../cli/lib/contracts/provider-catalog.mjs";
import { PERMISSION_OVERRIDE_MODES } from "../cli/lib/permission-override.mjs";
import { permissionProblem } from "../cli/lib/run-usage.mjs";
import { runChoices } from "../mobile/src/newAgentChoices.ts";
import { commandApprovalHint, providerLaunchPermissionOverrides, supportsSkipPermissions } from "../src/lib/agents/providerPermissions.ts";
import { providerCapabilities } from "../src/lib/settings/providerCapabilities.ts";
import modes from "../src/contracts/generated/providerPermissionModes.json" with { type: "json" };
import permissions from "../cli/lib/provider-permissions.json" with { type: "json" };

describe("permission choices projected from the native launch plans", () => {
  // The phone reads its language from the device's saved preferences.
  beforeAll(() => vi.stubGlobal("localStorage", { getItem: () => null }));
  afterAll(() => vi.unstubAllGlobals());

  it("requires a review for each new catalog entry", () => {
    expect(Object.keys(permissions)).toEqual(Object.keys(modes));
    expect([...Object.keys(modes), "kiro", "rovo-dev"].sort()).toEqual([...PROVIDER_IDS].sort());
  });

  it.each(PROVIDER_IDS)("%s agrees across Settings, Work, phone and CLI", (provider) => {
    const supported = modes[provider] ?? [];
    const overrides = Object.keys(PERMISSION_OVERRIDE_MODES).filter((key) => supported.includes(PERMISSION_OVERRIDE_MODES[key]));
    const policy = permissions[provider];
    const commandApproval = policy?.commandApproval ?? "unknown";
    const runsWithoutAsking = ["goose", "hermes", "kilocode", "opencode", "pi", "cline", "oh-my-pi"].includes(provider);
    expect(commandApproval === "does_not_ask").toBe(runsWithoutAsking);
    expect(commandApproval === "asks").toBe(["antigravity", "qwen-code", "continue", "charm"].includes(provider));
    if (policy) {
      expect(["asks", "does_not_ask", "unknown"]).toContain(policy.commandApproval);
      expect(policy.overrides).toEqual(overrides);
    }
    const capability = providerCapabilities(provider).find(({ key }) => key === "skipPermissions");
    expect(capability.supported).toBe(supported.includes("skip_permissions"));
    expect(supportsSkipPermissions(provider)).toBe(capability.supported);
    expect(Boolean(commandApprovalHint(provider))).toBe(runsWithoutAsking);
    expect(capability.detail).toBe(policy?.skipArgument);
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
    }
    expect(permissionProblem({ provider })).toBeNull();
  });
});
