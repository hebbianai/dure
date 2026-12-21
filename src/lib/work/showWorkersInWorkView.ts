import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { useStore } from "@/store";

/** Bring this window's Work view forward with a lead selected and its Team
 * tab open on the right side. It opens no pane. */
export function showWorkersInWorkView(leadKey: string): void {
	const agent = useStore.getState().agents.find((each) => each.id === leadKey);
	const profile = agent
		? (agentManagerBackendProfileId(agent) ?? LOCAL_BACKEND_PROFILE)
		: LOCAL_BACKEND_PROFILE;
	const rowKey = agentKey(profile, leadKey);
	useWorkConversationStore.getState().select(rowKey);
	useWorkSideStore.getState().openTab(rowKey, "team");
	useWindowSidebarStore.getState().setTab("work");
}
