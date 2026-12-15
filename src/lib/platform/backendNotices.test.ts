import { afterEach, describe, expect, it } from "vitest";
import { setLang } from "@/lib/i18n";
import type { AppCompatibility } from "@/lib/platform/backendCompatibility";
import { backendNotices } from "@/lib/platform/backendNotices";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { testProfileEvidence } from "@/test/dureBackendRouteFixtures";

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

const remote = { host: "build.example.test", port: 22, user: "dure" };
const outdated = (
	profileId: string,
	reason: "features" | "fix",
	version: string | null = null,
): BackendStatus => ({
	profileId,
	profile: testProfileEvidence(profileId),
	remote,
	kind: "outdated",
	reason,
	version,
});

describe("backendNotices", () => {
	it("shows nothing while the app matches and no backend is outdated", () => {
		expect(backendNotices(null, [])).toEqual([]);
		expect(
			backendNotices(compatibility("current"), [
				{
					profileId: "behind",
					profile: testProfileEvidence("behind"),
					remote,
					kind: "behind",
					version: "0.2.80",
				},
				{
					profileId: "away",
					profile: testProfileEvidence("away"),
					remote,
					kind: "unreachable",
				},
				{
					profileId: "new",
					profile: testProfileEvidence("new"),
					remote,
					kind: "current",
					version: "0.2.86",
				},
				{
					profileId: "asking",
					profile: testProfileEvidence("asking"),
					remote,
					kind: "checking",
				},
			]),
		).toEqual([]);
	});

	it("says why each outdated backend is and opens Settings → Backends", () => {
		setLang("en");
		const [notice] = backendNotices(compatibility("current"), [
			outdated("build-vm", "features", "0.2.63"),
			{
				profileId: "away",
				profile: testProfileEvidence("away"),
				remote,
				kind: "unreachable",
			},
			outdated("old-vm", "fix", "0.2.90"),
		]);

		expect(notice).toEqual({
			id: "backend-release",
			label: "Backend outdated",
			detail: [
				"This app runs Dure 0.2.86.",
				"build-vm lacks features this app uses.",
				"Dure 0.2.95 has a fix old-vm lacks.",
			],
			tone: "warning",
			action: {
				settingsPage: "backends",
				hint: "Click to see your backends.",
			},
		});
	});

	it("says a replaced backend must be pinned again, and that comes first", () => {
		setLang("en");
		const replaced: BackendStatus = {
			profileId: "lab",
			profile: testProfileEvidence("lab"),
			remote,
			kind: "replaced",
		};
		expect(backendNotices(compatibility("current"), [replaced])).toEqual([
			{
				id: "backend-release",
				label: "Backend replaced",
				detail: ["lab was replaced on its host. Pin it again to use it here."],
				tone: "warning",
				action: {
					settingsPage: "backends",
					hint: "Click to see your backends.",
				},
			},
		]);

		const [both] = backendNotices(compatibility("current"), [
			outdated("build-vm", "features", "0.2.63"),
			replaced,
		]);
		expect(both?.label).toBe("Backend replaced");
		expect(both?.detail).toEqual([
			"lab was replaced on its host. Pin it again to use it here.",
			"This app runs Dure 0.2.86.",
			"build-vm lacks features this app uses.",
		]);
	});

	it("keeps the app's own skew next to an outdated backend", () => {
		const notices = backendNotices(compatibility("version-skew"), [
			outdated("vm", "features"),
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
