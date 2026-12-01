// The title bar's backend notices: each says what is out of step and the next
// step, and none shows while everything matches.
import { currentLang, t } from "@/lib/i18n";
import type { AppCompatibility } from "@/lib/platform/backendCompatibility";
import type { OlderBackendRelease } from "@/lib/platform/backendReleaseWatch";
import { type DocsSection, publicDocsUrl } from "@/lib/platform/publicDocs";

export interface BackendNotice {
	readonly id: string;
	readonly label: string;
	/** The tooltip and accessible description, one sentence per entry. */
	readonly detail: readonly string[];
	readonly tone: "warning" | "critical";
	/** Where the notice leads, when its next step is written down. */
	readonly href?: string;
}

/** docs/public/<locale>/cli-and-automation.mdx, "Update a backend". The
 * translated anchors are percent-encoded: 更新后端, バックエンドを更新する,
 * 백엔드-업데이트. */
const UPDATE_A_BACKEND: DocsSection = {
	en: "update-a-backend",
	cn: "%E6%9B%B4%E6%96%B0%E5%90%8E%E7%AB%AF",
	jp: "%E3%83%90%E3%83%83%E3%82%AF%E3%82%A8%E3%83%B3%E3%83%89%E3%82%92%E6%9B%B4%E6%96%B0%E3%81%99%E3%82%8B",
	ko: "%EB%B0%B1%EC%97%94%EB%93%9C-%EC%97%85%EB%8D%B0%EC%9D%B4%ED%8A%B8",
};

/** This app's frontend against its own native backend: a restart realigns
 * them. */
function appBackendNotice(
	compatibility: AppCompatibility | null,
): BackendNotice | null {
	if (!compatibility || compatibility.mode === "current") return null;
	if (compatibility.backend?.features.includes("windows.desktop-preview-v1")) {
		return {
			id: "windows-preview",
			label: t("workspace.windowsPreview.label"),
			detail: [t("workspace.windowsPreview.detail")],
			tone: "warning",
		};
	}
	const skewOnly = compatibility.mode === "version-skew";
	return {
		id: "app-backend",
		label: skewOnly
			? t("workspace.backendSkew.outdated")
			: t("workspace.backendSkew.incompatible"),
		detail: [
			t("workspace.backendSkew.detail", {
				front: compatibility.frontendBuildId,
				back: compatibility.backend?.buildId ?? "legacy",
			}),
		],
		tone: skewOnly ? "warning" : "critical",
	};
}

/** Configured backends on an older Dure release than this app: they are
 * updated on their own hosts, by the steps in the docs. */
function backendReleaseNotice(
	olderBackends: readonly OlderBackendRelease[],
): BackendNotice | null {
	if (olderBackends.length === 0) return null;
	return {
		id: "backend-release",
		label: t("workspace.backendSkew.outdated"),
		detail: [
			...olderBackends.map((backend) =>
				backend.version === null
					? t("workspace.backendRelease.unreported", {
							backend: backend.profileId,
							app: backend.appVersion,
						})
					: t("workspace.backendRelease.older", {
							backend: backend.profileId,
							version: backend.version,
							app: backend.appVersion,
						}),
			),
			t("workspace.backendRelease.action"),
		],
		tone: "warning",
		href: publicDocsUrl(currentLang(), "cli-and-automation", UPDATE_A_BACKEND),
	};
}

export function backendNotices(
	compatibility: AppCompatibility | null,
	olderBackends: readonly OlderBackendRelease[],
): BackendNotice[] {
	return [
		appBackendNotice(compatibility),
		backendReleaseNotice(olderBackends),
	].filter((notice): notice is BackendNotice => notice !== null);
}
