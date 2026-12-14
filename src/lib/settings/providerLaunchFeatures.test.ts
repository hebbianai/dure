import { describe, expect, it } from "vitest";
import { providerLaunchFeatureRows } from "@/lib/settings/providerLaunchFeatures";
import type { ProviderLaunchDefaultsDocumentV1 } from "@/lib/settings/providerLaunchDefaultsContract";

const fingerprint = `sha256:${"a".repeat(64)}`;

describe("provider launch feature rows", () => {
	it("lists Claude's Code Mode, on only where the launch defaults turn it on", () => {
		const off: ProviderLaunchDefaultsDocumentV1 = {
			schemaVersion: 1,
			revision: 1,
			defaults: { claude: { permissionMode: "require_approvals" } },
			fingerprint,
		};
		expect(providerLaunchFeatureRows(["codex", "claude"], off)).toEqual([
			{ provider: "claude", feature: "experimental_code_mode", enabled: false },
		]);
		const on: ProviderLaunchDefaultsDocumentV1 = {
			...off,
			schemaVersion: 2,
			defaults: {
				claude: {
					permissionMode: "require_approvals",
					features: ["experimental_code_mode"],
				},
			},
		};
		expect(providerLaunchFeatureRows(["claude"], on)).toEqual([
			{ provider: "claude", feature: "experimental_code_mode", enabled: true },
		]);
	});

	it("has no rows for providers that offer none or before a projection", () => {
		expect(providerLaunchFeatureRows(["codex", "gemini"], null)).toEqual([]);
		expect(providerLaunchFeatureRows(["claude"], null)).toEqual([
			{ provider: "claude", feature: "experimental_code_mode", enabled: false },
		]);
	});
});
