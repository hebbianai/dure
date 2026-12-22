// What the quick message box's host (#3098) reads of Work and asks of it in
// the main window: Work's rows as recipients, and Work's New box.
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { presentedAgentDisplayState } from "@/lib/agents/agentStateModel";
import { nativeConversationRecord } from "@/lib/agents/nativeConversationView";
import { requestQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { t } from "@/lib/i18n";
import { type QuickTarget, quickTargets } from "@/lib/quickMessage/quickMessageModel";
import { type QuickPromptAgent, quickPromptAgent, useQuickPrompt } from "@/lib/quickMessage/quickMessagePrompt";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { followWorkListedRows, readWorkListedRows } from "@/lib/work/workListedRows";
import { workPromptAway, workPromptListed, workPromptRecord, workRowBox } from "@/lib/work/workRowBox";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The agent whose own composer Work's column shows for it now, as that
 * column reads the agent (WorkConversation.tsx): by the Host's runtime and
 * the display state every surface shows, "unknown" while unobserved. `away`
 * while its Host only says nothing of its conversation for a moment
 * (`workPromptAway`). None for an agent whose Host has finished no turn:
 * whether its column shows the composer yet takes a read of its
 * conversation, and the list makes none (`workPromptListed`). None either
 * for one whose draft left this window with its pane: its composer here
 * takes no words, in Work as in the box. */
function promptAgent(agent: Agent): { prompt: QuickPromptAgent; away: boolean } | undefined {
	const store = useStore.getState();
	if (store.chatDraftMoves[agent.id]?.role === "departed") return undefined;
	const resolved = useAgentAttention.getState().displayStates[agent.id];
	const activity = store.agentActivity[agent.id];
	const state = resolved !== undefined || activity !== undefined ? presentedAgentDisplayState(resolved, activity) : "unknown";
	const runtime = store.sessionAgentRuntimeState[agent.sessionId];
	const conversation = nativeConversationRecord(agent, runtime, state);
	const record = workPromptRecord(conversation, state);
	if (record) return workPromptListed(record) ? { prompt: quickPromptAgent(agent, record), away: false } : undefined;
	return workPromptAway(conversation, state) ? { prompt: quickPromptAgent(agent, undefined), away: true } : undefined;
}

/** Work's rows, with the box Work shows for each. `chosen` is the row the
 * box writes to: where that is an agent's own composer, it stays so while
 * the agent's Host only says nothing of it for a moment, though no other
 * row is offered on that. */
export function readQuickTargets(chosen?: string): readonly QuickTarget[] {
	const runtime = useStore.getState().sessionAgentRuntimeState;
	const list = directConversations();
	const { none } = useQuickPrompt.getState();
	return quickTargets(readWorkListedRows().rows, {
		boxOf: (row) => workRowBox(row, row.app && runtime[row.app.sessionId]),
		promptOf: (row) => {
			const found = row.app && promptAgent(row.app);
			if (!found) return undefined;
			if (found.away) return row.key === chosen ? found.prompt : undefined;
			// Its conversation, read, showed the terminal alone.
			return none[row.key] !== found.prompt.read ? found.prompt : undefined;
		},
		filesOn: (profile) => list.workspaceOf(profile)?.files !== undefined,
		withDetail: (name, detail) => t("app.menuBar.rowDetail", { name, detail }),
	});
}

/** Which of the app's agents have their own composer in Work, and at which
 * read of their conversation: none while their Host says nothing of it. */
function promptAgents(): string {
	return JSON.stringify(useStore.getState().agents.map((agent) => promptAgent(agent)?.prompt.read ?? null));
}

/** Calls `changed` whenever what `readQuickTargets` reads may have changed,
 * until the returned function is called: Work's rows, and whether an agent's
 * own composer shows, which follows its Host's runtime too. */
export function followQuickTargets(changed: () => void): () => void {
	let prompts = promptAgents();
	const stops = [
		followWorkListedRows(changed),
		useStore.subscribe((state, previous) => {
			if (
				state.sessionAgentRuntimeState === previous.sessionAgentRuntimeState &&
				state.agentActivity === previous.agentActivity &&
				state.chatDraftMoves === previous.chatDraftMoves
			) {
				return;
			}
			const now = promptAgents();
			if (now === prompts) return;
			prompts = now;
			changed();
		}),
	];
	return () => {
		for (const stop of stops) stop();
	};
}

/** Work's New box, in this window brought forward. */
export async function openNewAgent(): Promise<void> {
	await bringWindowForward();
	requestQuickDispatch();
}
