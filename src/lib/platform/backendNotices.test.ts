import { afterEach, describe, expect, it } from "vitest";
import { ensureLangLoaded, setLang, t } from "@/lib/i18n";
import { LANGUAGES } from "@/locales/languages";
import type { AppCompatibility } from "@/lib/platform/backendCompatibility";
import { backendNotices } from "@/lib/platform/backendNotices";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import { NO_PREVIOUS_BACKEND } from "@/lib/platform/previousBackend";
import { previousBackendFixture } from "@/test/previousBackendFixture";

const noticesOf = (
	compatibility: AppCompatibility | null,
	backends: readonly BackendStatus[],
	previous = NO_PREVIOUS_BACKEND,
) => backendNotices(compatibility, backends, previous);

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
): BackendStatus => ({ profileId, remote, kind: "outdated", reason, version });

describe("backendNotices", () => {
	it.each(LANGUAGES)("names Servers in both title bar links in $id", async ({ id }) => {
		await ensureLangLoaded(id);
		setLang(id);
		const notices = noticesOf(null, [outdated("vm", "features")], previousBackendFixture());
		expect(notices).toHaveLength(2);
		for (const { action } of notices) {
			expect(action?.settingsPage).toBe("backends");
			expect(action?.hint).toContain(t("settings.nav.servers"));
		}
	});

	it("shows nothing while the app matches and no backend is outdated", () => {
		expect(noticesOf(null, [])).toEqual([]);
		expect(
			noticesOf(compatibility("current"), [
				{ profileId: "behind", remote, kind: "behind", version: "0.2.80" },
				{ profileId: "away", remote, kind: "unreachable" },
				{ profileId: "new", remote, kind: "current", version: "0.2.86" },
				{ profileId: "asking", remote, kind: "checking" },
			]),
		).toEqual([]);
	});

	it("says why each outdated backend is and opens Settings → Servers", () => {
		setLang("en");
		const [notice] = noticesOf(compatibility("current"), [
			outdated("build-vm", "features", "0.2.63"),
			{ profileId: "away", remote, kind: "unreachable" },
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
				hint: "Click to open Servers.",
			},
		});
	});

	it("says a replaced backend must be pinned again, and that comes first", () => {
		setLang("en");
		const replaced: BackendStatus = {
			profileId: "lab",
			remote,
			kind: "replaced",
		};
		expect(noticesOf(compatibility("current"), [replaced])).toEqual([
			{
				id: "backend-release",
				label: "Backend replaced",
				detail: ["lab was replaced on its host. Pin it again to use it here."],
				tone: "warning",
				action: {
					settingsPage: "backends",
					hint: "Click to open Servers.",
				},
			},
		]);

		const [both] = noticesOf(compatibility("current"), [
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
		const notices = noticesOf(compatibility("version-skew"), [
			outdated("vm", "features"),
		]);

		expect(notices.map((notice) => [notice.id, notice.tone])).toEqual([
			["app-backend", "warning"],
			["backend-release", "warning"],
		]);
		expect(notices[0]?.action).toBeUndefined();
	});

	it("leads with an older backend in this computer's way, until it is gone", () => {
		for (const end of [null, "asking"] as const) {
			const notices = noticesOf(
				compatibility("current"),
				[outdated("vm", "features")],
				previousBackendFixture({}, end),
			);
			expect(notices.map(({ id }) => id)).toEqual([
				"previous-backend",
				"backend-release",
			]);
			expect(notices[0]).toMatchObject({
				label: "Older backend running",
				tone: "warning",
				action: { settingsPage: "backends" },
			});
		}
		expect(
			noticesOf(null, [], previousBackendFixture({}, "starting")),
		).toEqual([]);
		// One that serves on is not why the new one hasn't started.
		expect(
			noticesOf(null, [], previousBackendFixture({ state: "answers" })),
		).toEqual([]);
	});

	it("marks an incompatible native backend as critical", () => {
		expect(noticesOf(compatibility("degraded"), [])).toMatchObject([
			{ id: "app-backend", label: "Backend incompatible", tone: "critical" },
		]);
	});
});
