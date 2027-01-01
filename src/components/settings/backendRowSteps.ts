import { Pin, RefreshCw, Server } from "lucide-react";
import type { RowLine, StepsLink } from "@/components/settings/BackendRowLine";
import { t } from "@/lib/i18n";
import type { FailedJumpHost } from "@/lib/ipc/dureBackendJumpHost";
import {
	type BackendAction,
	type BackendActionFailure,
	type BackendActionRun,
	backendActionFailureIsFact,
	backendActionWaits,
} from "@/lib/platform/backendActions";
import type { BackendFailedCheck } from "@/lib/platform/backendReleaseWatch";
import {
	type BackendStatus,
	MINIMUM_BACKEND_RELEASE,
} from "@/lib/platform/backendStatus";
import { LINGERING_FIX_COMMAND } from "../../../cli/lib/host-lingering.mjs";

/** The steps an action's link opens: how to set a backend up or add its
 * profile again for its Host, or how to update one, which also say how to
 * pin its profile to a replacing backend. */
const actionSteps = (action: BackendAction, label: string): StepsLink => ({
	label: t(label),
	section:
		action === "setup" || action === "pinAgain"
			? "add-a-remote-backend"
			: "update-a-backend",
});

/** Refusals whose fix is a command to run on the host. */
const FAILURE_COMMANDS: Partial<Record<BackendActionFailure, string>> = {
	lingering: LINGERING_FIX_COMMAND,
};

/** Refusals whose next step is another section than the action's own. */
const FAILURE_STEPS: Partial<Record<BackendActionFailure, () => StepsLink>> = {
	otherBackend: () => ({
		label: t("settings.backends.addAgainSteps"),
		section: "add-a-remote-backend",
	}),
};

/** A server that refused: what to do stands below its line, as one step. */
const SAYS_ITS_STEP: ReadonlySet<BackendActionFailure> = new Set(["login", "serverKey"]);

/** Each action's control and the keys of what its run says. */
export const ACTION_UI = {
	setup: {
		icon: Server,
		label: "settings.backends.setup.label",
		busy: "settings.backends.setup.busy",
		starting: "settings.backends.setup.starting",
		done: "settings.backends.setup.done",
		steps: "settings.backends.setupSteps",
	},
	update: {
		icon: RefreshCw,
		label: "common.update",
		busy: "common.updating",
		starting: "settings.backends.update.starting",
		done: "settings.backends.update.updated",
		steps: "settings.backends.updateSteps",
	},
	repin: {
		icon: Pin,
		label: "settings.backends.repin.label",
		busy: "settings.backends.repin.busy",
		starting: "settings.backends.repin.starting",
		done: "settings.backends.repin.done",
		steps: "settings.backends.repinSteps",
	},
	pinAgain: {
		icon: Pin,
		label: "settings.backends.pinAgain.label",
		busy: "settings.backends.pinAgain.busy",
		starting: "settings.backends.pinAgain.starting",
		done: "settings.backends.pinAgain.done",
		steps: "settings.backends.repinSteps",
	},
} as const satisfies Record<BackendAction, unknown>;

/** Where this window's action for the backend stands, once one started.
 * `user` is the account the backend runs as on its host. */
export function actionLine(
	run: BackendActionRun | undefined,
	user: string,
): RowLine | null {
	if (!run) return null;
	const ui = ACTION_UI[run.action];
	switch (run.phase) {
		case "running":
			return {
				text: run.progress
					? t(`settings.backends.${run.action}.stage.${run.progress.stage}`, {
							name: run.progress.name ?? "",
						})
					: t(ui.starting),
				tone: "progress",
			};
		case "done":
			return {
				text: t(ui.done, { version: run.version ?? "" }),
				tone: "done",
			};
		case "failed":
			return {
				text: t(`settings.backends.${run.action}.failed.${run.failure}`, {
					user,
				}),
				link: SAYS_ITS_STEP.has(run.failure)
					? undefined
					: (FAILURE_STEPS[run.failure]?.() ?? actionSteps(run.action, ui.steps)),
				command: FAILURE_COMMANDS[run.failure],
				// What the host is, said plainly: nothing failed that a retry fixes.
				tone: backendActionFailureIsFact(run.failure)
					? undefined
					: backendActionWaits(run.failure)
						? "waiting"
						: "failed",
			};
	}
}

/** Why a replaced backend wasn't pinned again by itself, when a check
 * failed, naming both releases where an older one came with them. */
function replacedLine(failed: BackendFailedCheck | undefined): string {
	if (!failed) return t("settings.backends.next.replaced");
	if (failed.check === "olderRelease" && failed.releases)
		return t(
			"settings.backends.next.replacedCheck.olderReleaseNamed",
			failed.releases,
		);
	return t(`settings.backends.next.replacedCheck.${failed.check}`);
}

/** Which jump host stopped the way to a backend, and why. */
function jumpHostLine(jumpHost: FailedJumpHost): RowLine {
	const key = `settings.backends.next.jumpHost.${jumpHost.failure}`;
	if (jumpHost.failure === "unclear") return { text: t(key) };
	const { name } = jumpHost;
	return { text: t(key, { jumpHost: name }), host: name };
}

/** What to do about a backend. */
export function nextStep(
	backend: BackendStatus,
	appVersion: string | undefined,
): RowLine | null {
	const update = actionSteps("update", "settings.backends.updateSteps");
	switch (backend.kind) {
		case "outdated":
			return {
				text:
					backend.reason === "fix"
						? t("settings.backends.next.fix", {
								minimum: MINIMUM_BACKEND_RELEASE,
							})
						: t("settings.backends.next.features"),
				link: update,
			};
		case "behind":
			return {
				text: t("settings.backends.next.behind", { app: appVersion ?? "" }),
				link: update,
			};
		case "replaced":
			return { text: replacedLine(backend.failedCheck) };
		case "notPinned":
			return {
				text: t("settings.backends.next.notPinned"),
				link: actionSteps("pinAgain", "settings.backends.repinSteps"),
			};
		// Its profile serves no Host here, so there is none to set it up on.
		case "gone":
			return {
				text: t("settings.backends.host.gone"),
				link: actionSteps("setup", "settings.backends.setupSteps"),
			};
		case "unreachable":
			// The way out is at the jump host, not in the pin.
			if (backend.jumpHost) return jumpHostLine(backend.jumpHost);
			return {
				text: t("settings.backends.next.unreachable"),
				link: actionSteps("repin", "settings.backends.repinSteps"),
			};
		default:
			return null;
	}
}
