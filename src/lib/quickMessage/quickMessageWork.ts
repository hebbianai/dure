// What the quick message box's host (#3098) reads of Work and asks of it in
// the main window: Work's rows as recipients, and Work's New box.
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { presentedAgentDisplayState } from "@/lib/agents/agentStateModel";
import { requestQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { t } from "@/lib/i18n";
import { type QuickTarget, quickTargets } from "@/lib/quickMessage/quickMessageModel";
import { type QuickPromptAgent, quickPromptAgent, useQuickPrompt } from "@/lib/quickMessage/quickMessagePrompt";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { followWorkListedRows, readWorkListedRows } from "@/lib/work/workListedRows";
import { workPromptRecord, workRowBox } from "@/lib/work/workRowBox";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The agent whose own composer Work's column shows for it now, as that
 * column reads the agent (WorkConversation.tsx): by the Host's runtime and
 * the display state every surface shows, "unknown" while unobserved. */
function promptAgent(agent: Agent): QuickPromptAgent | undefined {
	const store = useStore.getState();
	const resolved = useAgentAttention.getState().displayStates[agent.id];
	const activity = store.agentActivity[agent.id];
	const state = resolved !== undefined || activity !== undefined ? presentedAgentDisplayState(resolved, activity) : "unknown";
	const record = workPromptRecord(agent, store.sessionAgentRuntimeState[agent.sessionId], state);
	return record && quickPromptAgent(agent, record);
}

/** Work's rows, with the box Work shows for each. */
export function readQuickTargets(): readonly QuickTarget[] {
	const runtime = useStore.getState().sessionAgentRuntimeState;
	const list = directConversations();
	const { none } = useQuickPrompt.getState();
	return quickTargets(readWorkListedRows().rows, {
		boxOf: (row) => workRowBox(row, row.app && runtime[row.app.sessionId]),
		promptOf: (row) => {
			const prompt = row.app && promptAgent(row.app);
			// Its conversation, read, showed the terminal alone.
			return prompt && none[row.key] !== prompt.read ? prompt : undefined;
		},
		filesOn: (profile) => list.workspaceOf(profile)?.files !== undefined,
		withDetail: (name, detail) => t("app.menuBar.rowDetail", { name, detail }),
	});
}

/** Which of the app's agents have their own composer in Work, and at which
 * read of their conversation. */
function promptAgents(): string {
	return JSON.stringify(useStore.getState().agents.map((agent) => promptAgent(agent)?.read ?? null));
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
				state.agentActivity === previous.agentActivity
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
