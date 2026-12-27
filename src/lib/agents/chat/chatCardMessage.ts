import {
	currentProviderExit,
	exitResume,
} from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type {
	AgentChatSessionView,
	AgentChatSettledSnapshot,
} from "@/lib/agents/chat/agentChatSessionView";
import { presentProviderExit } from "@/lib/agents/chat/providerExitPresentation";
import { t } from "@/lib/i18n";
import { backendWaitWords } from "@/lib/work/conversationWait";

/** What a Chat pane's status card says about a conversation that lost its
 * session or its connection, and the one way on while there is one. */
export interface ChatCardMessage {
	readonly text: string;
	readonly action?: {
		readonly run: "resumeProvider" | "retryConnection";
		readonly label: string;
	};
}

/** Undefined while there is nothing to say. The first connection is nothing to
 * say: the card's row reads connecting for as long as it takes. A queued
 * prompt that waits on a Resume reads as an ended session (#3475). */
export function chatCardMessage(
	session: Pick<
		AgentChatSettledSnapshot,
		"phase" | "page" | "reconnecting" | "providerResume" | "backendWait" | "backendServer"
	> &
		Partial<
			Pick<AgentChatSettledSnapshot, "queuedMessages" | "startingForInput">
		> &
		Pick<AgentChatSessionView, "runtimeWait">,
	restingSinceMs?: number,
): ChatCardMessage | undefined {
	if (session.backendWait === "waiting") return undefined;
	if (session.backendWait) return {
		text: backendWaitWords(session.backendWait, session.backendServer),
		...(session.backendWait === "unreachable" && {
			action: { run: "retryConnection", label: t("common.retry") },
		}),
	};
	const exit = currentProviderExit(session);
	const ended = exit && presentProviderExit(exit, exitResume(session, exit), false, undefined, restingSinceMs);
	// Resume reads the conversation again as it goes; that is not another event
	// until it fails.
	if (ended?.pending && session.phase !== "error") {
		return { text: t("terminal.recovery.resuming") };
	}
	const reconnecting = session.reconnecting
		? t("agents.chat.reconnecting")
		: undefined;
	if (session.phase === "error") {
		return {
			text: reconnecting ?? t("agents.chat.loadFailed"),
			action: { run: "retryConnection", label: t("common.retry") },
		};
	}
	if (reconnecting) return { text: reconnecting };
	if (!ended || session.phase !== "ready") return undefined;
	return {
		// A wait that only a person's fix ends says so, as its alert does.
		text:
			ended.outcome?.message ??
			(exit.wait?.kind === "person" ? ended.cause?.message : undefined) ??
			ended.ended.message,
		action: { run: "resumeProvider", label: ended.action },
	};
}
