// Opens the person's conversation with an agent in this window: Work on it
// while Work shows conversations, otherwise Channels on the same
// conversation. A click on the agent's alert (#3105) and the menu bar
// (#3098) open it so.
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { openTeamConversation } from "@/lib/team/openTeamConversation";
import {
	useWorkConversationStore,
	type WorkConversationPlace,
} from "@/lib/work/workConversationStore";
import { workPreviewOn } from "@/lib/work/workPreview";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { bringWindowForward } from "@/lib/workspace/window/bringWindowForward";

/** By where its backend keeps it, so one not listed yet, such as one an
 * agent's first message just made, opens once Work lists it. */
export async function openWorkConversation({
	organization,
	conversation,
}: WorkConversationPlace, options?: { focusComposer?: boolean }): Promise<void> {
	await bringWindowForward();
	useWorkNewStore.getState().close();
	if (!workPreviewOn()) {
		openTeamConversation({ organization, conversation });
		return;
	}
	if (options?.focusComposer) useWorkConversationStore.getState().requestComposer({ organization, conversation });
	useWorkConversationStore.getState().open({ organization, conversation });
	useWindowSidebarStore.getState().setTab("work");
}
