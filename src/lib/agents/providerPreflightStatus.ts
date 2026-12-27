// Maps a provider preflight result into localized UI copy for Settings › Agent
// CLI and desktop launch refusals.
//
// Checking failure and absence are different states: an environment or
// interactive-shell lookup failure never claims "Not installed" or offers
// Install. The native side's English `message` (redacted and bounded at the
// native boundary) sits beneath `detail` where the surface has room.

import { t } from "@/lib/i18n";
import type { ProviderPreflight, ProviderPreflightStatus } from "@/lib/ipc";

type PreflightTone = "ok" | "warn";

type NotReadyKey = "unknown" | "missing" | "unusable";

type PreflightKey = "checking" | "installed" | NotReadyKey;

export interface PreflightDisplay {
	/** What the probe said, for decisions such as offering Install. */
	key: PreflightKey;
	/** The state word for `key`, in the app's language. */
	label: string;
	tone: PreflightTone;
	/** Why the CLI is not ready, in the app's language. Absent while checking
	 *  and once ready: the row shows the executable's path then. */
	detail?: string;
	/** The preflight's own words, shown beneath `detail`. */
	message?: string;
}

const LABEL: Record<PreflightKey, () => string> = {
	checking: () => t("common.checking"),
	installed: () => t("common.installed"),
	unknown: () => t("common.unverified"),
	missing: () => t("common.notInstalled"),
	unusable: () => t("settings.providers.cli.unusable"),
};

interface NotReady {
	key: NotReadyKey;
	detail: (preflight: ProviderPreflight) => string;
}

/** The path a found-but-unusable command was found at; the command name when
 *  the backend did not report one. */
const foundAt = (preflight: ProviderPreflight) => preflight.commandPath ?? preflight.command;

type NotReadyStatus = Exclude<ProviderPreflightStatus, "ready">;

/** Every status that is not `ready`, with its word and its sentence. */
const NOT_READY: Record<NotReadyStatus, NotReady> = {
	environment_timeout: {
		key: "unknown",
		detail: ({ command }) => t("settings.providers.cli.environmentTimeout", { command }),
	},
	environment_failed: {
		key: "unknown",
		detail: ({ command }) => t("settings.providers.cli.environmentFailed", { command }),
	},
	not_found: {
		key: "missing",
		detail: ({ command }) => t("settings.providers.cli.notFound", { command }),
	},
	path_missing: {
		key: "missing",
		detail: ({ command }) => t("settings.providers.cli.outsidePath", { command }),
	},
	broken_symlink: {
		key: "unusable",
		detail: (preflight) => t("settings.providers.cli.brokenLink", { path: foundAt(preflight) }),
	},
	not_executable: {
		key: "unusable",
		detail: (preflight) =>
			t("settings.providers.cli.notExecutable", { path: foundAt(preflight) }),
	},
	version_timeout: {
		key: "unknown",
		detail: ({ command, versionTimeoutMs }) =>
			t("settings.providers.cli.versionTimeout", {
				command,
				seconds: Math.round(versionTimeoutMs / 1000),
			}),
	},
	version_failed: {
		key: "unknown",
		detail: ({ command }) => t("settings.providers.cli.versionFailed", { command }),
	},
};

function shown(key: PreflightKey, sentences: Pick<PreflightDisplay, "detail" | "message"> = {}): PreflightDisplay {
	const tone = key === "checking" || key === "installed" ? "ok" : "warn";
	return { key, label: LABEL[key](), tone, ...sentences };
}

export function preflightDisplay(
	preflight: ProviderPreflight | null | undefined,
): PreflightDisplay {
	if (preflight === undefined) return shown("checking");
	if (preflight === null) return shown("unknown", { detail: t("settings.providers.statusCheckFailed") });
	if (preflight.ready) return shown("installed");
	const notReady = NOT_READY[preflight.status as NotReadyStatus] as NotReady | undefined;
	const message = preflight.message.trim();
	const native = message ? { message } : {};
	if (notReady?.key === "missing" && preflight.interactiveEnvironment === "timeout") {
		return shown("unknown", {
			detail: t("settings.providers.cli.interactiveEnvironmentTimeout", {
				command: preflight.command,
			}),
			...native,
		});
	}
	if (notReady?.key === "missing" && preflight.interactiveEnvironment === "failed") {
		return shown("unknown", {
			detail: t("settings.providers.cli.interactiveEnvironmentFailed", {
				command: preflight.command,
			}),
			...native,
		});
	}
	return shown(notReady?.key ?? "unknown", {
		detail: notReady?.detail(preflight) ?? t("settings.providers.statusCheckFailed"),
		// The native words would only say "not found" a second time.
		...(preflight.status !== "not_found" && native),
	});
}
