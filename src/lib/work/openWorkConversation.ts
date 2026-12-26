// Opens the person's conversation with an agent in this window's Work view.
// A click on the agent's alert (#3105) and the menu bar (#3098) open it so.
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { type AgentOpening, workRowKeyOf } from "@/lib/work/agentInWork";
import {
	useWorkConversationStore,
	type WorkConversationPlace,
} from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";
import type { Agent } from "@/types";

/** By where its backend keeps it, so one not listed yet, such as one an
 * agent's first message just made, opens once Work lists it. */
export async function openWorkConversation({
	organization,
	conversation,
}: WorkConversationPlace, options?: { focusComposer?: boolean }): Promise<void> {
	await bringWindowForward();
	useWorkNewStore.getState().close();
	if (options?.focusComposer) useWorkConversationStore.getState().requestComposer({ organization, conversation });
	useWorkConversationStore.getState().open({ organization, conversation });
	useWindowSidebarStore.getState().setTab("work");
}

/** Opens one of the app's agents in Work in this window, whether or not it
 * wrote to the person yet, as the in-app list of what waits does (#3113):
 * its conversation, or its own terminal beside that (#4173). */
export async function openAgentInWork(agent: Agent, opening: AgentOpening = "conversation"): Promise<void> {
	await bringWindowForward();
	useWorkNewStore.getState().close();
	useWorkConversationStore.getState().select(workRowKeyOf(agent), { terminal: opening === "terminal" });
	useWindowSidebarStore.getState().setTab("work");
}
