import { describe, expect, it } from "vitest";
import {
	agentDisplayName,
	normalizeAgentDisplayName,
} from "@/lib/agents/agentDisplayName";

describe("agentDisplayName", () => {
	it("keeps the immutable launch name separate from the user-visible label", () => {
		expect(agentDisplayName({ name: "codex-1", displayName: "릴리스 점검" })).toBe(
			"릴리스 점검",
		);
		expect(agentDisplayName({ name: "codex-1" })).toBe("codex-1");
	});

	it("treats blank and canonical values as clearing the override", () => {
		expect(normalizeAgentDisplayName("codex-1", "  ")).toBeUndefined();
		expect(normalizeAgentDisplayName("codex-1", " codex-1 ")).toBeUndefined();
		expect(normalizeAgentDisplayName("codex-1", " QA ")).toBe("QA");
	});

	it("keeps a name as its backend does: one line of at most 60 characters", () => {
		expect(normalizeAgentDisplayName("codex-1", "two\n lines")).toBe("two lines");
		expect(normalizeAgentDisplayName("codex-1", "🙂".repeat(61))).toBe("🙂".repeat(60));
	});

	it("cuts an old longer name between written characters, never inside one", () => {
		// Each family is five code points, the accented letter two.
		const family = "👨\u200d👩\u200d👧";
		expect(normalizeAgentDisplayName("codex-1", `${"a".repeat(57)}${family}`)).toBe("a".repeat(57));
		expect(normalizeAgentDisplayName("codex-1", `${"a".repeat(55)}${family}${family}`)).toBe(
			"a".repeat(55) + family,
		);
		expect(normalizeAgentDisplayName("codex-1", `${"a".repeat(59)}e\u0301`)).toBe("a".repeat(59));
	});
});
