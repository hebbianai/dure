import { describe, expect, it } from "vitest";
import {
	PROVIDER_IDS,
	PROVIDERS,
	orderedProviders,
	canLaunchProvider,
} from "@/lib/agents/providerCatalog";

describe("provider catalog runtime boundary", () => {
	it("does not carry terminal-text presentation or identity inference", () => {
		for (const specification of Object.values(PROVIDERS)) {
			expect(specification).not.toHaveProperty("detect");
			expect(specification).not.toHaveProperty("terminalScreenProjection");
			expect(specification).not.toHaveProperty("runtimeInterruptions");
		}
	});
});

it("puts featured agents first, then installed agents, then the rest in catalog order", () => {
	const ordered = orderedProviders(["gemini", "qwen-code"]);
	expect(ordered.slice(0, 6)).toEqual([
		"claude",
		"codex",
		"kimi",
		"antigravity",
		"gemini",
		"qwen-code",
	]);
	expect(new Set(ordered)).toEqual(
		new Set(PROVIDER_IDS.filter((id) => !PROVIDERS[id].shutdownDate)),
	);
});

it("uses the turn-end requirement and the execution platform for new starts", () => {
	for (const platform of ["macos", "linux", undefined] as const)
		expect(canLaunchProvider("antigravity", platform)).toBe(true);
	expect(canLaunchProvider("antigravity", "windows")).toBe(false);
	const original = PROVIDERS.gemini;
	try {
		PROVIDERS.gemini = { ...original, turnEndRequiresPosixPlugin: true };
		expect(canLaunchProvider("gemini", "windows")).toBe(false);
	} finally {
		PROVIDERS.gemini = original;
	}
});

it("offers Qwen after featured providers while exposing exact resume without account overlays", () => {
	expect(orderedProviders([])).toContain("qwen-code");
	expect(
		orderedProviders([]).filter((id) => PROVIDERS[id].featured),
	).not.toContain("qwen-code");
	expect(PROVIDERS["qwen-code"].resumeId?.("session-1")).toBe(
		"qwen --resume session-1",
	);
	expect(PROVIDERS["qwen-code"].configEnv).toBeUndefined();
});

it("keeps shutdown providers for history and excludes them from launch menus", () => {
	expect(PROVIDER_IDS).toContain("codebuff");
	expect(PROVIDERS.codebuff).toMatchObject({
		label: "Codebuff",
		logo: "codebuff",
		shutdownDate: "2026-12-01",
	});
	expect(
		orderedProviders([]).filter((id) => PROVIDERS[id].featured),
	).not.toContain("codebuff");
	expect(orderedProviders([])).not.toContain("codebuff");
});
