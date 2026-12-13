// The title bar's backend notices: each says what is out of step and the next
// step, and none shows while everything matches.
import { currentLang, t } from "@/lib/i18n";
import type { AppCompatibility } from "@/lib/platform/backendCompatibility";
import type { OlderBackendRelease } from "@/lib/platform/backendReleaseWatch";
import { publicDocsSectionUrl } from "@/lib/platform/publicDocs";

export interface BackendNotice {
	readonly id: string;
	readonly label: string;
	/** The tooltip and accessible description, one line per entry. */
	readonly detail: readonly string[];
	readonly tone: "warning" | "critical";
	/** The written-down next step the notice opens, and the line that says
	 * so. */
	readonly action?: { readonly href: string; readonly hint: string };
}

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
	const [first] = olderBackends;
	if (!first) return null;
	return {
		id: "backend-release",
		label: t("workspace.backendSkew.outdated"),
		detail: [
			t("workspace.backendRelease.app", { app: first.appVersion }),
			...olderBackends.map(({ profileId: backend, version }) =>
				version === null
					? t("workspace.backendRelease.unreported", { backend })
					: t("workspace.backendRelease.version", { backend, version }),
			),
		],
		tone: "warning",
		action: {
			href: publicDocsSectionUrl(currentLang(), "update-a-backend"),
			hint: t("workspace.backendRelease.action"),
		},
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
