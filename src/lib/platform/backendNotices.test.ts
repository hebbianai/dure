import { afterEach, describe, expect, it } from "vitest";
import { setLang } from "@/lib/i18n";
import type { AppCompatibility } from "@/lib/platform/backendCompatibility";
import { backendNotices } from "@/lib/platform/backendNotices";

function compatibility(
	mode: AppCompatibility["mode"],
	features: string[] = [],
): AppCompatibility {
	return {
		mode,
		comparisonBasis: "runtime-fingerprint",
		frontendBuildId: "0.2.86+front",
		frontendSourceRevision: null,
		frontendWorktreeOverlay: "unknown",
		frontendRuntimeFingerprint: null,
		backend: {
			name: "dure-backend",
			packageVersion: "0.2.86",
			protocolVersion: 1,
			buildId: "0.2.86+back",
			runtimeFingerprint: null,
			features,
		},
		missingFeatures: [],
	};
}

afterEach(() => setLang("en"));

describe("backendNotices", () => {
	it("shows nothing while the app and every backend match", () => {
		expect(backendNotices(null, [])).toEqual([]);
		expect(backendNotices(compatibility("current"), [])).toEqual([]);
	});

	it("names each older backend with both releases and links the update steps", () => {
		setLang("en");
		const [notice] = backendNotices(compatibility("current"), [
			{ profileId: "build-vm", version: "0.2.63", appVersion: "0.2.86" },
			{ profileId: "old-vm", version: null, appVersion: "0.2.86" },
		]);

		expect(notice).toEqual({
			id: "backend-release",
			label: "Backend outdated",
			detail: [
				"This app runs Dure 0.2.86. Backends on an older release:",
				"build-vm: Dure 0.2.63",
				"old-vm: too old to report its version",
			],
			tone: "warning",
			action: {
				href: "https://docs.dureai.dev/en/cli-and-automation#update-a-backend",
				hint: "Click for the update steps.",
			},
		});
	});

	it("keeps the app's own skew next to an older backend", () => {
		const notices = backendNotices(compatibility("version-skew"), [
			{ profileId: "vm", version: "0.2.63", appVersion: "0.2.86" },
		]);

		expect(notices.map((notice) => [notice.id, notice.tone])).toEqual([
			["app-backend", "warning"],
			["backend-release", "warning"],
		]);
		expect(notices[0]?.action).toBeUndefined();
	});

	it("marks an incompatible native backend as critical", () => {
		expect(backendNotices(compatibility("degraded"), [])).toMatchObject([
			{ id: "app-backend", label: "Backend incompatible", tone: "critical" },
		]);
	});
});
