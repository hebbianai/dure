import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { agentKey } from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";

/** Open Work on the conversation surface and optionally select a local agent. */
export function openWorkForQa(agentId?: string): void {
	if (useWorkNewStore.getState().open) useWorkNewStore.getState().close();
	useWindowSidebarStore.getState().setTab("work");
	if (agentId) {
		useWorkConversationStore
			.getState()
			.select(agentKey(LOCAL_BACKEND_PROFILE, agentId));
	}
}
