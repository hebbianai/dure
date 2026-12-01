import { readFileSync } from "node:fs";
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
				"Backend build-vm runs Dure 0.2.63; this app runs 0.2.86.",
				"Backend old-vm runs a Dure release older than this app's (0.2.86).",
				"Click for the update steps.",
			],
			tone: "warning",
			href: "https://docs.dureai.dev/en/cli-and-automation#update-a-backend",
		});
	});

	it("links the update steps' heading in the reader's docs language", () => {
		const older = [
			{ profileId: "vm", version: "0.2.63", appVersion: "0.2.86" },
		];
		const languages = [
			["en", "en"],
			["zh", "cn"],
			["ja", "jp"],
			["ko", "ko"],
			["fr", "en"],
		] as const;
		for (const [lang, docs] of languages) {
			setLang(lang);
			const href = new URL(backendNotices(null, older)[0]?.href ?? "");
			expect(href.pathname).toBe(`/${docs}/cli-and-automation`);
			// The docs derive a heading's anchor from its text.
			const anchors = readFileSync(
				new URL(
					`../../../docs/public/${docs}/cli-and-automation.mdx`,
					import.meta.url,
				),
				"utf8",
			)
				.split("\n")
				.filter((line) => line.startsWith("## "))
				.map((line) => line.slice(3).trim().toLowerCase().replaceAll(" ", "-"));
			expect(anchors).toContain(decodeURIComponent(href.hash.slice(1)));
		}
	});

	it("keeps the app's own skew next to an older backend", () => {
		const notices = backendNotices(compatibility("version-skew"), [
			{ profileId: "vm", version: "0.2.63", appVersion: "0.2.86" },
		]);

		expect(notices.map((notice) => [notice.id, notice.tone])).toEqual([
			["app-backend", "warning"],
			["backend-release", "warning"],
		]);
		expect(notices[0]?.href).toBeUndefined();
	});

	it("marks an incompatible native backend as critical", () => {
		expect(backendNotices(compatibility("degraded"), [])).toMatchObject([
			{ id: "app-backend", label: "Backend incompatible", tone: "critical" },
		]);
	});
});
