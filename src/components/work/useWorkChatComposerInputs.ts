import { useChatAttachmentTarget } from "@/components/agents/chat/useChatAttachmentTarget";
import { useAgentPaneLaunchSelection } from "@/components/workspace/useAgentSessionWindowLaunchSelection";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { CHAT_ATTACHMENTS_UNAVAILABLE } from "@/lib/agents/chat/chatAttachmentTarget";
import { cloudProvider } from "@/lib/work/cloudPlace";
import type { Agent } from "@/types";
import { remoteCloudSession } from "../../../cli/lib/contracts/remote-cloud.mjs";

/** What Work gives the composer of a Chat Agent's conversation, from the
 * agent and the window's shared session: the cloud the conversation runs
 * in, whether its thread there is lost, where its files go and the launch
 * pills it follows. They are computed in one place so that whatever sends
 * as that composer does sends by the same rules. */
export function useWorkChatComposerInputs(
	agent: Agent,
	session: Pick<AgentChatSessionView, "page">,
	/** The agent's pane whose launch pills the composer offers. */
	launchPaneId: string | undefined,
) {
	const cloud =
		session.page?.place?.kind === "cloud" && cloudProvider(agent.provider);
	const remote = remoteCloudSession(session.page?.place, session.page);
	const lostThread = Boolean(
		cloud &&
			!remote &&
			session.page &&
			!session.page.activeTurn &&
			!session.page.binding.providerConversationRef,
	);
	const localTarget = useChatAttachmentTarget(agent);
	// The model, effort and permissions of the agent's pane, while that pane
	// is in this window: every pick runs there (#2718). A cloud conversation
	// follows none.
	const launchSelection = useAgentPaneLaunchSelection(
		cloud ? undefined : launchPaneId,
	);
	return {
		/** The cloud provider the conversation runs in; none for one that
		 * runs on a computer. */
		cloud,
		/** The remote session the conversation shows, which keeps its thread. */
		remote,
		/** The cloud thread can no longer be resumed: the composer is closed. */
		disabled: lostThread,
		/** A cloud conversation takes no files. */
		attachmentTarget: cloud ? CHAT_ATTACHMENTS_UNAVAILABLE : localTarget,
		launchSelection,
	};
}
