import { describe, expect, it } from "vitest";
import {
	offeredLaunchFeatures,
	providerLaunchFeatureRows,
	providerLaunchFeaturesTurnedOn,
	sshAgentLaunchFeatures,
} from "@/lib/settings/providerLaunchFeatures";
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
		expect(providerLaunchFeatureRows(offeredLaunchFeatures(["codex", "claude"]), off)).toEqual([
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
		expect(providerLaunchFeatureRows(offeredLaunchFeatures(["claude"]), on)).toEqual([
			{ provider: "claude", feature: "experimental_code_mode", enabled: true },
		]);
	});

	it("has no rows for providers that offer none or before a projection", () => {
		expect(providerLaunchFeatureRows(offeredLaunchFeatures(["codex", "gemini"]), null)).toEqual([]);
		expect(providerLaunchFeatureRows(offeredLaunchFeatures(["claude"]), null)).toEqual([
			{ provider: "claude", feature: "experimental_code_mode", enabled: false },
		]);
	});
});

describe("an SSH Agent's launch features", () => {
	const document: ProviderLaunchDefaultsDocumentV1 = {
		schemaVersion: 2,
		revision: 2,
		defaults: {
			claude: {
				permissionMode: "require_approvals",
				features: ["retired_feature", "experimental_code_mode"],
			},
		},
		fingerprint,
	};
	const local = {
		providerLaunchDefaults: document,
		providerLaunchDefaultsProfileId: "local",
	};

	it("keeps what this computer turns on and the adapter offers", () => {
		expect(providerLaunchFeaturesTurnedOn("claude", local)).toEqual([
			"experimental_code_mode",
		]);
		expect(providerLaunchFeaturesTurnedOn("codex", local)).toEqual([]);
		expect(
			providerLaunchFeaturesTurnedOn("claude", {
				...local,
				providerLaunchDefaultsProfileId: "remote-box",
			}),
		).toEqual([]);
		expect(providerLaunchFeaturesTurnedOn("claude", {})).toEqual([]);
	});

	it("registers them only on an SSH Agent with any on", () => {
		expect(sshAgentLaunchFeatures({ kind: "ssh" }, "claude", local)).toEqual({
			launchFeatures: ["experimental_code_mode"],
		});
		expect(sshAgentLaunchFeatures({ kind: "local" }, "claude", local)).toEqual(
			{},
		);
		expect(sshAgentLaunchFeatures({ kind: "ssh" }, "codex", local)).toEqual(
			{},
		);
	});
});
