// The title bar's backend notices: each says what is out of step and the next
// step, and none shows while everything matches.
import { t } from "@/lib/i18n";
import type { ShownPreviousBackend } from "@/lib/ipc/durePreviousBackend";
import type { AppCompatibility } from "@/lib/platform/backendCompatibility";
import {
	type BackendStatus,
	MINIMUM_BACKEND_RELEASE,
} from "@/lib/platform/backendStatus";
import { previousBackendInTheWay } from "@/lib/platform/previousBackend";

export interface BackendNotice {
	readonly id: string;
	readonly label: string;
	/** The tooltip and accessible description, one line per entry. */
	readonly detail: readonly string[];
	readonly tone: "warning" | "critical";
	/** The Settings page the notice opens, and the line that says so. */
	readonly action?: { readonly settingsPage: string; readonly hint: string };
}

function serversAction() {
	return {
		settingsPage: "backends",
		hint: t("workspace.backendRelease.action", { page: t("settings.nav.servers") }),
	};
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
 * and the notice opens the page that lists every backend. A replaced backend
 * can't be used here at all until it is pinned again, so it names the notice
 * when there is one (#1932). */
function backendReleaseNotice(
	backends: readonly BackendStatus[],
	appVersion: string | undefined,
): BackendNotice | null {
	const replaced = backends.filter((backend) => backend.kind === "replaced");
	const outdated = backends.flatMap((backend) =>
		backend.kind === "outdated" ? [backend] : [],
	);
	if (replaced.length === 0 && outdated.length === 0) return null;
	return {
		id: "backend-release",
		label:
			replaced.length > 0
				? t("workspace.backendSkew.replaced")
				: t("workspace.backendSkew.outdated"),
		detail: [
			...replaced.map(({ profileId: backend }) =>
				t("workspace.backendRelease.replaced", { backend }),
			),
			...(appVersion && outdated.length > 0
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
		action: serversAction(),
	};
}

/** An older backend that keeps this app's own from taking over (#1995): until
 * it is gone, nothing here reaches a backend on this computer. */
function previousBackendNotice(
	previous: ShownPreviousBackend,
): BackendNotice | null {
	if (!previousBackendInTheWay(previous)) return null;
	return {
		id: "previous-backend",
		label: t("workspace.previousBackend.label"),
		detail: [t("workspace.previousBackend.detail")],
		tone: "warning",
		action: serversAction(),
	};
}

export function backendNotices(
	compatibility: AppCompatibility | null,
	backends: readonly BackendStatus[],
	previous: ShownPreviousBackend,
): BackendNotice[] {
	return [
		previousBackendNotice(previous),
		appBackendNotice(compatibility),
		backendReleaseNotice(backends, compatibility?.backend?.packageVersion),
	].filter((notice): notice is BackendNotice => notice !== null);
}
