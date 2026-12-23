// What the quick message box's host (#3098) reads of Work and asks of it in
// the main window: Work's rows as recipients, and Work's New box.
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { presentedAgentDisplayState } from "@/lib/agents/agentStateModel";
import { chatAttachmentTarget } from "@/lib/agents/chat/chatAttachmentTarget";
import { conversationPlace } from "@/lib/agents/chat/conversationPresentationState";
import { nativeConversationRecord } from "@/lib/agents/nativeConversationView";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { requestQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { t } from "@/lib/i18n";
import { type QuickTarget, quickTargets } from "@/lib/quickMessage/quickMessageModel";
import {
	type QuickPromptAgent,
	quickChatPromptAgent,
	quickPromptAgent,
	useQuickPrompt,
} from "@/lib/quickMessage/quickMessagePrompt";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { followWorkListedRows, readWorkListedRows } from "@/lib/work/workListedRows";
import { workChatPrompt, workPromptAway, workPromptListed, workPromptRecord, workRowBox } from "@/lib/work/workRowBox";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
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
 * takes no words, in Work as in the box.
 *
 * A Chat agent's column shows its Chat composer, and no Host reports it:
 * the list goes by its display state alone, and reads no session
 * (`workChatPrompt`). Its messages take files where it runs, and none in a
 * cloud. */
function promptAgent(agent: Agent): { prompt: QuickPromptAgent; away: boolean } | undefined {
	const store = useStore.getState();
	if (store.chatDraftMoves[agent.id]?.role === "departed") return undefined;
	const resolved = useAgentAttention.getState().displayStates[agent.id];
	const activity = store.agentActivity[agent.id];
	const state = resolved !== undefined || activity !== undefined ? presentedAgentDisplayState(resolved, activity) : "unknown";
	const chat = agentSessionWindowTarget(agent);
	if (chat?.kind === "chat") {
		const offered = workChatPrompt(state);
		if (!offered) return undefined;
		const files =
			conversationPlace(agent.id) !== "cloud" &&
			chatAttachmentTarget(agent, store.projects, store.sshHosts).kind !== "unavailable";
		return { prompt: quickChatPromptAgent(agent, chat.profile, files), away: offered === "away" };
	}
	const runtime = store.sessionAgentRuntimeState[agent.sessionId];
	const conversation = nativeConversationRecord(agent, runtime, state);
	const record = workPromptRecord(conversation, state);
	if (record) return workPromptListed(record) ? { prompt: quickPromptAgent(agent, record), away: false } : undefined;
	return workPromptAway(conversation, state) ? { prompt: quickPromptAgent(agent, undefined), away: true } : undefined;
}

/** Work's rows, with the box Work shows for each. `chosen` is the row the
 * box writes to: where that is an agent's own composer, it stays so while
 * the agent's Host only says nothing of it for a moment (or, for a Chat
 * agent, nothing says yet how it is), though no other row is offered on
 * that. */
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
			// A terminal agent's conversation, read, showed the terminal alone.
			return found.prompt.chat || none[row.key] !== found.prompt.read ? found.prompt : undefined;
		},
		filesOn: (profile) => list.workspaceOf(profile)?.files !== undefined,
		withDetail: (name, detail) => t("app.menuBar.rowDetail", { name, detail }),
	});
}

/** Which of the app's agents have their own composer in Work, and at which
 * read of their conversation: none while their Host says nothing of it. Of
 * a Chat agent, which no Host reports: whether its composer is offered to
 * all or only kept, and whether it takes files. */
function promptAgents(): string {
	return JSON.stringify(
		useStore.getState().agents.map((agent) => {
			const found = promptAgent(agent);
			if (!found) return null;
			return found.prompt.chat ? [found.away, found.prompt.files] : found.prompt.read;
		}),
	);
}

/** Calls `changed` whenever what `readQuickTargets` reads may have changed,
 * until the returned function is called: Work's rows, which follow the
 * display states a Chat agent's composer is offered by, and whether an
 * agent's own composer shows, which follows its Host's runtime too. */
export function followQuickTargets(changed: () => void): () => void {
	let prompts = promptAgents();
	// Whatever says so, what the next change is compared with is what was
	// last told: a composer that went with one of these and comes back with
	// the other is told both times.
	const tell = () => {
		prompts = promptAgents();
		changed();
	};
	const stops = [
		followWorkListedRows(tell),
		useStore.subscribe((state, previous) => {
			if (
				state.sessionAgentRuntimeState === previous.sessionAgentRuntimeState &&
				state.agentActivity === previous.agentActivity &&
				state.chatDraftMoves === previous.chatDraftMoves &&
				state.sshHosts === previous.sshHosts
			) {
				return;
			}
			if (promptAgents() !== prompts) tell();
		}),
	];
	return () => {
		for (const stop of stops) stop();
	};
}

/** The agent's pane, in this window brought forward: the pane it has, or a
 * new one in the Space shown. Says whether there was one to show or a
 * place to open one. */
export async function openAgentPane(agentId: string): Promise<boolean> {
	await bringWindowForward();
	return revealAgent(agentId);
}

/** Work's New box, in this window brought forward. */
export async function openNewAgent(): Promise<void> {
	await bringWindowForward();
	requestQuickDispatch();
}
