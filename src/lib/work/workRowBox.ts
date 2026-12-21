// Which box Work shows for one of its rows (#2651, #3111), decided in one
// place: Work's screen draws it, and the quick message box (#3098) offers the
// same agents the same way.
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import {
	type LiveNativeConversationRecordV1,
	nativeConversationRecord,
	nativeConversationViewAvailability,
} from "@/lib/agents/nativeConversationView";
import type { Agent } from "@/types";

/** The person's conversation with the agent (`conversation`); until the
 * agent wrote to them, its own work with its own box where its provider
 * shows one here (`agentWork`), else a box whose first send opens their
 * conversation (`writeFirst`). */
export type WorkRowBox = "conversation" | "agentWork" | "writeFirst";

export function workRowBox(
	row: { written: boolean; app?: Agent },
	runtime: HmuxAgentRuntimeState | undefined,
): WorkRowBox {
	if (row.written || !row.app) return "conversation";
	return nativeConversationViewAvailability(row.app, runtime).offered ? "agentWork" : "writeFirst";
}

/** The running conversation an `agentWork` row's column can show the agent's
 * own composer for (WorkConversation.tsx): a terminal agent's, recorded for
 * the running terminal generation, and not signed out, where the composer's
 * place says so instead. None for a column that shows the terminal alone or
 * the ended session, nor for a Chat agent, which has no terminal and so no
 * such record: its column shows the chat session's composer. `state` is the
 * agent's display state, "unknown" while unobserved. The composer itself
 * stands once the conversation's first rows are read (`workPromptShown`). */
export function workPromptRecord(
	agent: Agent,
	runtime: HmuxAgentRuntimeState | undefined,
	state: AgentDisplayState,
): LiveNativeConversationRecordV1 | undefined {
	if (state === "signedOut") return undefined;
	const record = nativeConversationRecord(agent, runtime, state);
	return record?.kind === "live" ? record : undefined;
}

/** Whether the column of a running conversation shows it with the composer,
 * by its transcript's page: `reading` before the first read, and `false`
 * where there is nothing of it to show, or it can't be read, so the column
 * shows the terminal in its place. */
export function workPromptShown(
	page: { rows: readonly unknown[]; liveText: readonly unknown[]; hasMore: boolean } | null | undefined,
	readFailed: boolean,
): boolean | "reading" {
	if (page === undefined && !readFailed) return "reading";
	return !!page && (page.rows.length > 0 || page.liveText.length > 0 || page.hasMore);
}
