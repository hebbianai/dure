import { describe, expect, it } from "vitest";
import { avatarTint } from "@/lib/team/principalLine";

describe("avatarTint", () => {
	it("gives one person the same tint every time, and people different ones", () => {
		expect(avatarTint("p-mina")).toBe(avatarTint("p-mina"));
		const tints = new Set(
			["p-mina", "p-ray", "p-ana", "p-theo", "p-1", "p-2", "p-3", "p-4"].map(avatarTint),
		);
		expect(tints.size).toBeGreaterThan(3);
		for (const tint of tints) expect(tint).toBeGreaterThanOrEqual(0);
		for (const tint of tints) expect(tint).toBeLessThan(10);
	});
});
