import { AgentChatSurface } from "@/components/agents/chat/AgentChatSurface";
import type { IDockviewPanelProps } from "dockview-react";
import { AgentChatPendingAnswer } from "@/components/agents/chat/AgentChatPendingAnswer";
import type { ChatRuntimeRepairView } from "@/components/agents/chat/ChatRuntimeRepairNotice";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import type { ProviderCatalogSource } from "@/lib/agents/providerModelCatalogSource";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type { ChatAttachmentTarget } from "@/lib/agents/chat/chatAttachmentTarget";

/** A Chat Agent's conversation and composer. Presentation only: the pane, its
 * large window and a shared conversation all render it, so runtime side
 * effects stay with the owner of the session and launch selection. */
export function StructuredAgentChatSurface({
	session,
	paneApi,
	disabled,
	attachmentTarget,
	launchSelection,
	catalogSource,
	onReady,
	recovery,
	onNewConversation,
	runtimeRepair,
}: {
	session: AgentChatSessionView;
	paneApi?: IDockviewPanelProps["api"];
	disabled?: boolean;
	attachmentTarget?: ChatAttachmentTarget;
	launchSelection?: AgentRuntimeLaunchSelectionView;
	catalogSource?: ProviderCatalogSource;
	onReady?: () => void;
	recovery?: ChatTurnFailureRecovery;
	onNewConversation?: () => void;
	runtimeRepair?: ChatRuntimeRepairView;
}) {
	const typography = useChatContentTypography();
	return (
		<AgentChatSurface
			session={session}
			paneApi={paneApi}
			disabled={disabled}
			attachmentTarget={attachmentTarget}
			typography={typography}
			launchSelection={launchSelection}
			catalogSource={catalogSource}
			onReady={onReady}
			recovery={recovery}
			onNewConversation={onNewConversation}
			runtimeRepair={runtimeRepair}
			renderPending={(pending) => (
				<AgentChatPendingAnswer session={session} pending={pending} />
			)}
		/>
	);
}
