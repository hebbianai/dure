import { t } from "@/lib/i18n";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";
import { momentLabel } from "@/lib/ui/moment";

/** What a pane that lost its session says about it: docked below the last
 * screen, or on a status card, which has room for one short line. */
export interface SessionRecoveryCopy {
	readonly pane: string;
	readonly card: string;
}

const everywhere = (text: string): SessionRecoveryCopy => ({
	pane: text,
	card: text,
});

export function sessionRecoveryCopy(
	recovery: Pick<TerminalAttachRecovery, "intent" | "worktree" | "signIn" | "restingSinceMs">,
	found: {
		/** The recorded checkout is gone. */
		readonly worktreeMissing: boolean;
		/** The provider stopped at its sign-in screen. */
		readonly signInRequired: boolean;
		/** Its Host process is gone, and nobody asked yet whether it ended. */
		readonly endUnconfirmed?: boolean;
	},
): SessionRecoveryCopy {
	if (found.worktreeMissing && recovery.worktree) {
		return {
			pane: t("terminal.recovery.worktreeMissingBody", {
				branch: recovery.worktree.branch,
			}),
			card: t("terminal.recovery.worktreeMissingTitle"),
		};
	}
	if (found.signInRequired) {
		const account = recovery.signIn?.accountName;
		return {
			pane: account
				? t("terminal.recovery.signInBody", { account })
				: t("terminal.recovery.signInBodyUnnamed"),
			card: t("terminal.recovery.signInTitle"),
		};
	}
	if (recovery.restingSinceMs !== undefined && recovery.intent === "resume") {
		return {
			pane: t("sessions.recovery.resting", {
				time: momentLabel(recovery.restingSinceMs, Date.now()),
			}),
			card: t("agents.row.resting"),
		};
	}
	if (recovery.intent === "reconnect" || found.endUnconfirmed) {
		return everywhere(t("terminal.failure.connection"));
	}
	if (recovery.intent === "start_fresh") {
		// No conversation is known that a person could go on with.
		return {
			pane: t("agents.conversation.sessionEnded"),
			card: t("terminal.recovery.title"),
		};
	}
	return everywhere(t("sessions.recovery.ended"));
}
