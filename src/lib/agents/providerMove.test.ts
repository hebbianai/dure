import { describe, expect, it } from "vitest";
import { providerMoveTarget } from "./providerMove";

describe("providerMoveTarget", () => {
	it("offers Codex to a Claude Chat agent in any mode Codex has", () => {
		for (const mode of ["default", "auto_edit", "skip_permissions"] as const) {
			expect(providerMoveTarget("claude", mode)).toBe("codex");
		}
	});

	it("offers nothing to an agent in Plan, or to one already on Codex", () => {
		expect(providerMoveTarget("claude", "plan")).toBeUndefined();
		expect(providerMoveTarget("codex", "default")).toBeUndefined();
	});
});
