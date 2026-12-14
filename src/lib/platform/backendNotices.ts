// The title bar's backend notices: each says what is out of step and the next
// step, and none shows while everything matches.
import { t } from "@/lib/i18n";
import type { AppCompatibility } from "@/lib/platform/backendCompatibility";
import {
	type BackendStatus,
	MINIMUM_BACKEND_RELEASE,
} from "@/lib/platform/backendStatus";

export interface BackendNotice {
	readonly id: string;
	readonly label: string;
	/** The tooltip and accessible description, one line per entry. */
	readonly detail: readonly string[];
	readonly tone: "warning" | "critical";
	/** The Settings page the notice opens, and the line that says so. */
	readonly action?: { readonly settingsPage: string; readonly hint: string };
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

/** Configured SSH backends this app can't fully use: each line says why,
 * and the notice opens the page that lists every backend. */
function backendReleaseNotice(
	backends: readonly BackendStatus[],
	appVersion: string | undefined,
): BackendNotice | null {
	const outdated = backends.flatMap((backend) =>
		backend.kind === "outdated" ? [backend] : [],
	);
	if (outdated.length === 0) return null;
	return {
		id: "backend-release",
		label: t("workspace.backendSkew.outdated"),
		detail: [
			...(appVersion
				? [t("workspace.backendRelease.app", { app: appVersion })]
				: []),
			...outdated.map(({ profileId: backend, reason }) =>
				reason === "fix"
					? t("workspace.backendRelease.lacksFix", {
							backend,
							minimum: MINIMUM_BACKEND_RELEASE,
						})
					: t("workspace.backendRelease.lacksFeatures", { backend }),
			),
		],
		tone: "warning",
		action: {
			settingsPage: "backends",
			hint: t("workspace.backendRelease.action"),
		},
	};
}

export function backendNotices(
	compatibility: AppCompatibility | null,
	backends: readonly BackendStatus[],
): BackendNotice[] {
	return [
		appBackendNotice(compatibility),
		backendReleaseNotice(backends, compatibility?.backend?.packageVersion),
	].filter((notice): notice is BackendNotice => notice !== null);
}
