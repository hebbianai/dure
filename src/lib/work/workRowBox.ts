// Which box Work shows for one of its rows (#2651, #3111), decided in one
// place: Work's screen draws it, and the quick message box (#3098) offers the
// same agents the same way.
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import {
	type LiveNativeConversationRecordV1,
	type NativeConversationRecordV1,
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
	// A resting child's terminal transcript is read-only. A first message
	// reaches the child by ID and lets its backend wake it.
	if (row.app.runParent && runtime?.lifecycle !== "running" &&
		useAgentAttention.getState().restingSince[row.app.id] !== undefined) return "writeFirst";
	return nativeConversationViewAvailability(row.app, runtime).offered ? "agentWork" : "writeFirst";
}

/** The running conversation an `agentWork` row's column shows the agent's
 * own composer for (WorkConversation.tsx, which decides by this): of
 * `record`, the agent's conversation as the column reads it
 * (`nativeConversationRecord`), the one recorded for the running terminal
 * generation, and not signed out, where the composer's place says so
 * instead. None for a column that shows the terminal alone or the ended
 * session, nor for a Chat agent, which has no terminal and so no such
 * record: its column shows the chat session's composer. `state` is the
 * agent's display state, "unknown" while unobserved. The composer itself
 * stands once the conversation's first rows are read (`workPromptShown`). */
export function workPromptRecord(
	record: NativeConversationRecordV1 | undefined,
	state: AgentDisplayState,
): LiveNativeConversationRecordV1 | undefined {
	return record?.kind === "live" && state !== "signedOut" ? record : undefined;
}

/** Whether the column shows no composer only because the agent's Host says
 * nothing of its running conversation for a moment (`record` is none): its
 * runtime is not known yet, not running yet, or names another terminal
 * generation than the agent's record (a reconnect, a transition). Nothing
 * ended by that, so a surface that wrote to the agent keeps it, with Send
 * off, until its Host says more. Not once the session ended or signed out:
 * then the column shows no composer until something else changes. */
export function workPromptAway(record: NativeConversationRecordV1 | undefined, state: AgentDisplayState): boolean {
	return record === undefined && state !== "exited" && state !== "signedOut";
}

/** Whether a list that reads no session (the quick message box's) may offer
 * the composer of a Chat agent's `agentWork` row. A Chat agent has no
 * terminal and no Host: its column shows the chat session's composer
 * whatever that session says (WorkConversation.tsx), and only the session
 * says whether it takes a message. So the list goes by the agent's display
 * state, "unknown" while unobserved.
 *
 * Not once that state is `exited`: its runtime was stopped, is parked for
 * repair, or sleeps until input wakes it. This is narrower than Work, by a
 * decision on #3098. Work still lists such an agent while it is pinned, has
 * a conversation or needs the person (conversationList.ts); its column
 * there still shows the composer, and a message from Work to a sleeping
 * Codex or Pi agent is queued and wakes it. The quick message box writes to
 * none of them and leaves them to Dure. Listing holds no session: only the
 * sender of the one chosen does. A provider that exited while its runtime
 * still runs is not this state: that agent stays offered, and its composer
 * says that the provider exited.
 *
 * `away` while nothing says how it is, as for a moment after the app starts
 * or while its backend is not reached: nothing ended by that, so a surface
 * that wrote to the agent keeps it, and it is offered to no other. */
export function workChatPrompt(state: AgentDisplayState): "listed" | "away" | undefined {
	if (state === "exited") return undefined;
	return state === "unknown" ? "away" : "listed";
}

/** Whether a list that reads no conversation (the quick message box's) may
 * offer the composer of `record`: once the Host has finished a turn of it.
 * Before that the column may still show the terminal alone, and only a read
 * of the conversation says (`workPromptShown`); such a list asks for none.
 * Where the two differ, as for a conversation resumed in a new terminal,
 * which has rows before its first turn there ends, the list offers less
 * than the column shows, never more. */
export function workPromptListed(record: LiveNativeConversationRecordV1): boolean {
	return Number(record.runtime.turnCompletedCount) > 0;
}

/** Whether the column of a running conversation shows it with the composer
 * (WorkConversation.tsx, which decides by this), by its transcript's page:
 * `reading` before the first read, and `false` where there is nothing of it
 * to show, or it can't be read, so the column shows the terminal in its
 * place. */
export function workPromptShown(
	page: { rows: readonly unknown[]; liveText: readonly unknown[]; hasMore: boolean } | null | undefined,
	readFailed: boolean,
): boolean | "reading" {
	if (page === undefined && !readFailed) return "reading";
	return !!page && (page.rows.length > 0 || page.liveText.length > 0 || page.hasMore);
}
