import { describe, expect, it } from "vitest";
import { resolveDefaultProvider } from "@/lib/agents/defaultProvider";

describe("resolveDefaultProvider", () => {
	it("returns the preferred provider when it is available", () => {
		expect(resolveDefaultProvider("codex", ["claude", "codex", "kimi"])).toBe("codex");
	});
	it("honors an explicit preference even when another provider is installed", () => {
		expect(
			resolveDefaultProvider("claude", ["claude", "codex", "kimi"], ["codex"]),
		).toBe("claude");
	});
	it("prefers the first installed available provider when unset (Auto)", () => {
		expect(
			resolveDefaultProvider(undefined, ["claude", "codex", "kimi", "gemini"], ["codex", "gemini"]),
		).toBe("codex");
		expect(
			resolveDefaultProvider(undefined, ["claude", "codex", "kimi", "gemini"], ["gemini"]),
		).toBe("gemini");
	});
	it("ignores installed providers outside the available list", () => {
		expect(
			resolveDefaultProvider(undefined, ["claude", "codex", "kimi"], ["gemini"]),
		).toBe("claude");
	});
	it("falls back to the first available provider when unset (Auto) and nothing is installed", () => {
		expect(resolveDefaultProvider(undefined, ["claude", "codex"])).toBe("claude");
		expect(resolveDefaultProvider(undefined, ["claude", "codex"], [])).toBe("claude");
	});
	it("ignores a stored preference for a provider that is no longer available", () => {
		// A persisted pref can outlive an uninstall; it must not leak through.
		expect(resolveDefaultProvider("gemini", ["claude", "codex"])).toBe("claude");
		expect(resolveDefaultProvider("gemini", ["claude", "codex"], ["codex"])).toBe("codex");
	});
});

it("treats a shutdown preference and stale installation as Auto", () => {
	expect(resolveDefaultProvider("codebuff", ["codebuff", "codex"], ["codebuff"])).toBe("codex");
});
