import { useChatAttachmentTarget } from "@/components/agents/chat/useChatAttachmentTarget";
import { useApprovedPlanPermissionSelection } from "@/components/agents/chat/useApprovedPlanPermissionSelection";
import { useChatLaunchSelectionOwner } from "@/components/agents/chat/useChatLaunchSelectionOwner";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { CHAT_ATTACHMENTS_UNAVAILABLE } from "@/lib/agents/chat/chatAttachmentTarget";
import { cloudProvider } from "@/lib/work/cloudPlace";
import type { Agent } from "@/types";
import { remoteCloudSession } from "../../../cli/lib/contracts/remote-cloud.mjs";

/** What Work gives the composer of a Chat Agent's conversation, from the
 * agent and the window's shared session: the cloud the conversation runs
 * in, whether its thread there is lost, where its files go and the launch
 * pills of the agent. They are computed in one place so that whatever sends
 * as that composer does sends by the same rules. */
export function useWorkChatComposerInputs(
	agent: Agent,
	session: AgentChatSessionView,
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
	// The agent's own model, effort and permissions, whether or not a pane of
	// it is open (#4171). A cloud conversation has none here, and where the
	// conversation runs is known once its page is read.
	const { launch, catalogSource, busy } = useWorkLaunchSelection(
		agent,
		session.page !== undefined && !cloud,
	);
	useApprovedPlanPermissionSelection(session, launch);
	const { launchSelection, composer } = useChatLaunchSelectionOwner(session, {
		agentId: agent.id,
		launch,
		catalogSource,
		busy,
	});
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
		/** What a change of those settings asks of the composer: to wait for a
		 * new runtime, and to say when a send of its own is on its way. */
		composer,
	};
}
