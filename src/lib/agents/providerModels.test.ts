import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import {
	catalogAllowsCustomModel,
	catalogAllowsSignIn,
	catalogEffortOptions,
	catalogModelMenu,
	humanizeModelId,
	observedEffortLevel,
	parseProviderCatalog,
	parseProviderModels,
	providerCatalogFailureReason,
	providerCatalogFailureText,
	sameObservedTurnEffort,
	sameObservedTurnModel,
} from "@/lib/agents/providerModels";

describe("humanizeModelId", () => {
	it("humanizes Claude ids without maintaining a model label registry", () => {
		expect(humanizeModelId("gpt-5.6-sol")).toBe("gpt-5.6-sol");
		expect(humanizeModelId("fable")).toBe("fable");
		expect(humanizeModelId("claude-opus-5")).toBe("Opus 5");
		expect(humanizeModelId("claude-fable-5")).toBe("Fable 5");
		expect(humanizeModelId("claude-sonnet-4-5-20250929")).toBe("Sonnet 4.5");
		expect(humanizeModelId("some-unknown-model")).toBe("some-unknown-model");
	});
});

describe("observed catalog options", () => {
	const models = [
		{
			value: "fable",
			resolvedModel: "claude-fable-5",
			displayName: "Fable",
			supportsEffort: true,
			supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
		},
		{
			value: "haiku",
			displayName: "Haiku",
			supportsEffort: false,
			supportedEffortLevels: [],
		},
	] as const;

	it("derives model options from what the runtime reported", () => {
		expect(catalogModelMenu("claude", models)).toEqual({
			options: [
				{ value: "fable", label: "Fable" },
				{ value: "haiku", label: "Haiku" },
			],
		});
	});

	it("says what a model needs and what the launch's runtime is when it is too old", () => {
		const recorded = [
			{ ...models[0], minimumRuntimeVersion: "2.1.290" },
			models[1],
		];
		expect(catalogModelMenu("claude", recorded, "2.1.234")).toEqual({
			options: [
				{
					value: "fable",
					label: "Fable",
					unavailableReason: t("agents.catalog.modelNeedsNewerRuntime", {
						program: "Claude Code",
						needed: "2.1.290",
					}),
				},
				{ value: "haiku", label: "Haiku" },
			],
			runtimeNote: t("agents.catalog.chatRuntimeVersion", {
				program: "Claude Code",
				running: "2.1.234",
			}),
		});
		const runnable = {
			options: [
				{ value: "fable", label: "Fable" },
				{ value: "haiku", label: "Haiku" },
			],
		};
		expect(catalogModelMenu("claude", recorded, "2.1.290")).toEqual(runnable);
		expect(catalogModelMenu("claude", recorded)).toEqual(runnable);
	});

	it("matches efforts by alias or resolved id and appends ultracode", () => {
		const byAlias = catalogEffortOptions("claude", models, "fable");
		expect(byAlias.map((option) => option.value)).toEqual([
			"low",
			"medium",
			"high",
			"xhigh",
			"max",
			"ultracode",
		]);
		expect(
			catalogEffortOptions("claude", models, "claude-fable-5").map(
				(option) => option.value,
			),
		).toEqual(byAlias.map((option) => option.value));
		expect(catalogEffortOptions("claude", models, "haiku")).toEqual([]);
	});

	it("offers only efforts every model supports when Auto has no observed model", () => {
		expect(
			catalogEffortOptions("codex", models, null).map((option) => option.value),
		).toEqual([]);
	});

	it("offers the provider default model's efforts for Auto", () => {
		const withDefault = [
			{
				value: "default",
				resolvedModel: "claude-fable-5",
				displayName: "Default",
				isDefault: true,
				supportsEffort: true,
				supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
			},
			...models,
		];
		expect(
			catalogEffortOptions("claude", withDefault, null).map(
				(option) => option.value,
			),
		).toEqual(["low", "medium", "high", "xhigh", "max", "ultracode"]);
	});
});

describe("parseProviderModels", () => {
	it("accepts future model and effort names and context-window qualifiers", () => {
		const models = parseProviderModels([
			{
				value: "provider-next[1m]",
				displayName: "Next",
				supportsEffort: true,
				supportedEffortLevels: ["deeper"],
			},
		]);
		expect(catalogModelMenu("codex", models ?? []).options).toEqual([
			{ value: "provider-next[1m]", label: "Next" },
		]);
		expect(
			catalogEffortOptions("codex", models ?? [], "provider-next[1m]"),
		).toEqual([{ value: "deeper", label: "Deeper" }]);
		expect(parseProviderModels([])).toEqual([]);
		expect(parseProviderModels(null)).toBeNull();
	});

	it("keeps the provider's default marker", () => {
		expect(
			parseProviderModels([
				{ value: "default", isDefault: true },
				{ value: "other", isDefault: "true" },
			])?.map((model) => model.isDefault),
		).toEqual([true, undefined]);
	});

	it("keeps only an exact recorded minimum", () => {
		expect(
			parseProviderModels([
				{ value: "fable", minimumRuntimeVersion: "2.1.290" },
				{ value: "opus", minimumRuntimeVersion: "2.1" },
				{ value: "haiku", minimumRuntimeVersion: 2 },
			])?.map((model) => model.minimumRuntimeVersion),
		).toEqual(["2.1.290", undefined, undefined]);
	});
});

describe("parseProviderCatalog", () => {
	it("names the Chat runtime's version only when it is exact", () => {
		expect(
			parseProviderCatalog({ models: [], chatRuntimeVersion: "2.1.337" }),
		).toEqual({ models: [], chatRuntimeVersion: "2.1.337" });
		expect(
			parseProviderCatalog({ models: [], chatRuntimeVersion: "next" }),
		).toEqual({ models: [] });
		expect(parseProviderCatalog({ models: [] })).toEqual({ models: [] });
		expect(parseProviderCatalog({ chatRuntimeVersion: "2.1.337" })).toBeNull();
	});
});

describe("provider catalog failure reasons", () => {
	const refused = (code: string) =>
		new DureBackendRequestError(code, "refused", {
			kind: "operation",
			disposition: "terminal",
		});

	it("classifies backend-named catalog refusals separately from generic failures", () => {
		expect(
			providerCatalogFailureReason(
				refused("provider_catalog_version_unsupported"),
			),
		).toBe("version_unsupported");
		expect(
			providerCatalogFailureReason(refused("provider_catalog_not_signed_in")),
		).toBe("not_signed_in");
		expect(
			providerCatalogFailureReason(refused("provider_catalog_unavailable")),
		).toBe("failed");
		expect(providerCatalogFailureReason(new Error("boom"))).toBe("failed");

		expect(providerCatalogFailureText("version_unsupported", "grok")).toBe(
			t("agents.catalog.versionUnsupported", { provider: "Grok Build" }),
		);
		expect(providerCatalogFailureText("not_signed_in", "grok")).toBe(
			t("agents.catalog.notSignedIn"),
		);
		expect(providerCatalogFailureText("failed", "grok")).toBe(
			t("agents.catalog.loadFailed"),
		);
	});

	it("offers custom model entry only when the installed version is unsupported and the provider takes a model flag", () => {
		expect(catalogAllowsCustomModel("grok", "version_unsupported")).toBe(true);
		expect(catalogAllowsCustomModel("grok", "not_signed_in")).toBe(false);
		expect(catalogAllowsCustomModel("grok", "failed")).toBe(false);
		expect(catalogAllowsCustomModel("grok", undefined)).toBe(false);
		expect(catalogAllowsCustomModel("amp", "version_unsupported")).toBe(false);
	});

	it("offers in-menu sign-in only when missing login and the host supports sign-in for that provider", () => {
		expect(catalogAllowsSignIn("grok", "not_signed_in", false)).toBe(true);
		expect(catalogAllowsSignIn("grok", "not_signed_in", true)).toBe(false);
		expect(catalogAllowsSignIn("claude", "not_signed_in", true)).toBe(true);
		expect(catalogAllowsSignIn("grok", "version_unsupported", false)).toBe(
			false,
		);
		expect(catalogAllowsSignIn("gemini", "not_signed_in", false)).toBe(false);
	});
});

describe("turn settings confirmation matching", () => {
	const claudeCatalog = [
		{
			value: "default",
			resolvedModel: "claude-opus-5-5[1m]",
			displayName: "Default",
			isDefault: true,
			supportsEffort: true,
			supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
		},
		{
			value: "opus",
			resolvedModel: "claude-opus-5-5[1m]",
			displayName: "Opus",
			supportsEffort: true,
			supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
		},
		{
			value: "opus[1m]",
			resolvedModel: "claude-opus-5-6[1m]",
			displayName: "Opus 1M",
			supportsEffort: true,
			supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
		},
		{
			value: "sonnet",
			resolvedModel: "claude-sonnet-5-6",
			displayName: "Sonnet",
			supportsEffort: true,
			supportedEffortLevels: ["low", "medium", "high", "xhigh", "max"],
		},
	];

	it("matches Claude aliases, [1m] qualifiers, and dated releases without 200k/1M false positives (#2718)", () => {
		// Real 1M transcript/catalog shapes
		expect(sameObservedTurnModel("claude", "default", "claude-opus-5-5[1m]", claudeCatalog)).toBe(true);
		expect(sameObservedTurnModel("claude", "opus", "claude-opus-5-5[1m]", claudeCatalog)).toBe(true);
		expect(sameObservedTurnModel("claude", "default", "opus", claudeCatalog)).toBe(true);
		// Exact catalog entry (`opus[1m]`) must not be shadowed by earlier `opus`.
		expect(sameObservedTurnModel("claude", "opus[1m]", "claude-opus-5-6[1m]", claudeCatalog)).toBe(true);
		expect(sameObservedTurnModel("claude", "opus[1m]", "claude-opus-5-5[1m]", claudeCatalog)).toBe(false);
		expect(sameObservedTurnModel("claude", "claude-opus-5-6[1m]", "claude-opus-5-6-20260501[1m]")).toBe(true);
		// Unqualified family alias without catalog matches canonical 200k or 1M
		expect(sameObservedTurnModel("claude", "opus", "claude-opus-5-6")).toBe(true);
		expect(sameObservedTurnModel("claude", "opus", "claude-opus-5-5[1m]")).toBe(true);
		expect(sameObservedTurnModel("claude", "claude-opus-5-6", "opus")).toBe(true);
		expect(sameObservedTurnModel("claude", "claude-haiku-4-5", "claude-haiku-4-5-20251001")).toBe(true);
		// Explicit 200k vs 1M switches must NOT match
		expect(sameObservedTurnModel("claude", "claude-opus-5-6[1m]", "claude-opus-5-6")).toBe(false);
		expect(sameObservedTurnModel("claude", "claude-opus-5-6", "claude-opus-5-6[1m]")).toBe(false);
		expect(sameObservedTurnModel("claude", "claude-opus-5-6[1m]", "claude-opus-5-6-20260501")).toBe(false);
		expect(sameObservedTurnModel("claude", "opus[1m]", "claude-opus-5-6", claudeCatalog)).toBe(false);
		expect(sameObservedTurnModel("claude", "opus[1m]", "claude-opus-5-6")).toBe(false);
		expect(sameObservedTurnModel("claude", "opus[1m]", "opus")).toBe(false);
		expect(sameObservedTurnModel("claude", "opus", "opus[1m]")).toBe(false);
		expect(sameObservedTurnModel("claude", "opus[1m]", "opus[200k]")).toBe(false);
		// Distinct models and other providers
		expect(sameObservedTurnModel("claude", "opus", "claude-sonnet-5-6", claudeCatalog)).toBe(false);
		expect(sameObservedTurnModel("claude", "opus", "sonnet", claudeCatalog)).toBe(false);
		expect(sameObservedTurnModel("claude", "opus", null, claudeCatalog)).toBe(false);
		expect(sameObservedTurnModel("codex", "gpt-5.6-sol", "gpt-5.6-sol")).toBe(true);
		expect(sameObservedTurnModel("codex", "gpt-5.6-sol", "gpt-5.6-luna")).toBe(false);
	});

	it("maps Claude ultracode to its xhigh effort rung when confirming picks (#2718)", () => {
		expect(observedEffortLevel("claude", "ultracode")).toBe("xhigh");
		expect(observedEffortLevel("claude", "max")).toBe("max");
		expect(observedEffortLevel("codex", "ultracode")).toBe("ultracode");
		expect(sameObservedTurnEffort("claude", "ultracode", "xhigh")).toBe(true);
		expect(sameObservedTurnEffort("claude", "xhigh", "ultracode")).toBe(true);
		expect(sameObservedTurnEffort("claude", "ultracode", "high")).toBe(false);
		expect(sameObservedTurnEffort("claude", "max", "high")).toBe(false);
		expect(sameObservedTurnEffort("codex", "ultracode", "xhigh")).toBe(false);
	});
});

it("offers no sign-in after shutdown on this computer or SSH", () => {
	expect(catalogAllowsSignIn("codebuff", "not_signed_in")).toBe(false);
	expect(catalogAllowsSignIn("codebuff", "not_signed_in", true)).toBe(false);
});

it("does not offer a custom model for Continue's Hub package option", () => {
	expect(catalogAllowsCustomModel("continue", "version_unsupported")).toBe(false);
});

it("preserves a manual catalog across absent, malformed and unavailable work metadata", () => {
	const base = { models: [{ value: "opaque", displayName: "Model" }] };
	const legacy = parseProviderCatalog(base);
	expect(legacy?.models).toHaveLength(1);
	expect(legacy?.workLevels).toBeUndefined();
	for (const workLevels of [true, null, { state: "ready", levels: { easy: [] } },
		{ state: "ready", levels: { hard: [], medium: [], easy: [null] } }]) {
		expect(parseProviderCatalog({ ...base, workLevels })).toEqual(legacy);
	}
	for (const workLevels of [
		{ state: "ready", levels: { hard: [], medium: [], easy: [] } },
		{ state: "unavailable", reason: "unconfirmed" },
	]) {
		expect(parseProviderCatalog({ ...base, workLevels })).toEqual({ ...legacy, workLevels });
	}
});
