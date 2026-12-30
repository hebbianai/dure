import { describe, expect, it, vi } from "vitest";
import { backendMovesAgent, providerMoveTarget } from "./providerMove";

const profiles = vi.hoisted(() => vi.fn());
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfilesIfAny: profiles,
}));

describe("providerMoveTarget", () => {
	it("offers no move for an agent whose service ended", () => {
		expect(providerMoveTarget("codebuff", "default", true)).toBeUndefined();
	});

	it("offers Codex to a Claude agent in any mode Codex has", () => {
		for (const mode of ["default", "auto_edit", "skip_permissions"] as const) {
			expect(providerMoveTarget("claude", mode, false)).toBe("codex");
			expect(providerMoveTarget("claude", mode, true)).toBe("codex");
		}
	});

	it("offers Claude Code to a Codex agent", () => {
		expect(providerMoveTarget("codex", "default", true)).toBe("claude");
		expect(providerMoveTarget("codex", "default", false)).toBe("claude");
	});

	it("offers Codex to a Chat of any other provider, as before Claude Code took one", () => {
		for (const provider of ["antigravity", "opencode", "pi"] as const)
			expect(providerMoveTarget(provider, "default", false)).toBe("codex");
	});

	it("offers nothing to a terminal of a provider that moves nowhere yet", () => {
		expect(providerMoveTarget("antigravity", "default", true)).toBeUndefined();
	});

	it("offers nothing to an agent in Plan", () => {
		expect(providerMoveTarget("claude", "plan", true)).toBeUndefined();
	});
});

describe("backendMovesAgent", () => {
	it("asks for a terminal's own capability for a move at rest", async () => {
		const missing = "agent_runtime.transition.provider_move.terminal.at_rest.v1";
		profiles.mockResolvedValue([{ id: "local", protocolSupported: true, missingCapabilities: [missing] }]);
		// It would tell a terminal at rest to go on with its last turn.
		expect(await backendMovesAgent("local", "codex", true, true)).toBe(false);
		expect(await backendMovesAgent("local", "codex", true)).toBe(true);
		expect(await backendMovesAgent("local", "codex", false, true)).toBe(true);
	});
});
