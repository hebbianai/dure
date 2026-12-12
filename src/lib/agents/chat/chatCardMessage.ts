import { currentProviderExit } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatSessionSnapshot } from "@/lib/agents/chat/agentChatSessionView";
import { presentProviderExit } from "@/lib/agents/chat/providerExitPresentation";
import { t } from "@/lib/i18n";

/** What a Chat pane's status card says about a conversation that lost its
 * session or its connection, and the one way on. */
export interface ChatCardMessage {
	readonly text: string;
	readonly action?: {
		readonly run: "resumeProvider" | "retryConnection";
		readonly label: string;
		/** It runs already. */
		readonly pending: boolean;
	};
}

/** Undefined while there is nothing to say. The first connection is nothing to
 * say: the card's row reads connecting for as long as it takes. */
export function chatCardMessage(
	session: Pick<
		AgentChatSessionSnapshot,
		"phase" | "page" | "reconnecting" | "providerResume"
	>,
): ChatCardMessage | undefined {
	const reconnecting = session.reconnecting
		? t("agents.chat.reconnecting")
		: undefined;
	if (session.phase === "error") {
		return {
			text: reconnecting ?? t("agents.chat.loadFailed"),
			action: {
				run: "retryConnection",
				label: t("common.retry"),
				pending: false,
			},
		};
	}
	if (reconnecting) return { text: reconnecting };
	const exit = session.phase === "ready" && currentProviderExit(session);
	if (!exit) return undefined;
	const { outcome, action, pending } = presentProviderExit(
		exit,
		session.providerResume,
	);
	return {
		text: outcome?.message ?? t("workspace.statusCard.sessionEnded"),
		action: { run: "resumeProvider", label: action, pending },
	};
}
