import { t } from "@/lib/i18n";
import type { TerminalAttachRecovery } from "@/lib/terminal/terminalAttachRecovery";

/** What a pane that lost its session says about it. */
export interface SessionRecoveryCopy {
	readonly title: string;
	readonly body: string;
	/** All of it in one line, for a status card: it has room for that and the
	 * ways on. */
	readonly card: string;
	/** The checkout the message is about. */
	readonly path?: string;
}

export function sessionRecoveryCopy(
	recovery: Pick<
		TerminalAttachRecovery,
		"intent" | "worktree" | "signIn" | "continuation"
	>,
	found: {
		/** The recorded checkout is gone. */
		readonly worktreeMissing: boolean;
		/** The provider stopped at its sign-in screen. */
		readonly signInRequired: boolean;
	},
): SessionRecoveryCopy {
	if (found.worktreeMissing && recovery.worktree) {
		const title = t("terminal.recovery.worktreeMissingTitle");
		return {
			title,
			card: title,
			body: t("terminal.recovery.worktreeMissingBody", {
				branch: recovery.worktree.branch,
			}),
			path: recovery.worktree.path,
		};
	}
	if (found.signInRequired) {
		const account = recovery.signIn?.accountName;
		const title = t("terminal.recovery.signInTitle");
		return {
			title,
			card: title,
			body: account
				? t("terminal.recovery.signInBody", { account })
				: t("terminal.recovery.signInBodyUnnamed"),
		};
	}
	const title = t("terminal.recovery.title");
	if (recovery.continuation) {
		const body = t("terminal.recovery.continuesBody", {
			name: recovery.continuation.agentName,
		});
		return { title, body, card: body };
	}
	if (recovery.intent === "reconnect") {
		const title = t("terminal.failure.connection");
		return { title, body: t("terminal.recovery.connectionBody"), card: title };
	}
	if (recovery.intent === "start_fresh") {
		// No conversation is known that a person could go on with.
		return {
			title,
			body: t("agents.conversation.sessionEnded"),
			card: title,
		};
	}
	return {
		title,
		body: t("terminal.recovery.body"),
		card: t("workspace.statusCard.sessionEnded"),
	};
}
