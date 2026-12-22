import type { ReactNode } from "react";
import type { IDockviewPanelProps } from "dockview-react";
import { AgentTeamLine } from "@/components/agents/AgentTeamLine";
import { AgentChatTranscript } from "@/components/agents/chat/AgentChatTranscript";
import { AgentGoalBar } from "@/components/agents/chat/AgentGoalBar";
import { ChatComposer } from "@/components/agents/chat/ChatComposer";
import type { ChatRuntimeRepairView } from "@/components/agents/chat/ChatRuntimeRepairNotice";
import type { ChatTurnFailureRecovery } from "@/components/agents/chat/ChatTurnFailureActions";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import type { ChatAttachmentTarget } from "@/lib/agents/chat/chatAttachmentTarget";
import type { AgentPendingRequestV1 } from "@/lib/agents/chat/agentConversationContract";

/** A Chat Agent's conversation with its team line, goal and composer below
 * it. The conversation is the same transcript the Work view shows. */
export function AgentChatSurface({
	session,
	paneApi,
	disabled = false,
	typography,
	launchSelection,
	replacing = false,
	onSubmittingChange,
	onOpenLaunchPane,
	attachmentTarget,
	renderPending,
	onReady,
	recovery,
	onNewConversation,
	runtimeRepair,
}: {
	session: AgentChatSessionView;
	paneApi?: IDockviewPanelProps["api"];
	disabled?: boolean;
	/** The pane's launch pills, its own or followed; this surface never
	 * inspects or mutates a runtime independently. */
	launchSelection?: AgentLaunchSelectionSurface;
	/** The pane's switch replaces the runtime. */
	replacing?: boolean;
	/** The pane that owns the pills hears of its composer's sends. */
	onSubmittingChange?: (submitting: boolean) => void;
	onOpenLaunchPane?: () => void;
	attachmentTarget?: ChatAttachmentTarget;
	/** Base font size (px), unitless line-height, and pane background; the
	 * whole transcript and composer scale via em-relative type and
	 * inheritance, and the surface shares the terminal palette's background
	 * so both pane kinds read as one surface. */
	typography?: { fontSize: number; lineHeight: number; background?: string };
	renderPending?: (request: AgentPendingRequestV1) => ReactNode;
	onReady?: () => void;
	/** Credential recoveries offered for a provider-reported turn failure. */
	recovery?: ChatTurnFailureRecovery;
	/** The pane's "new conversation" control, run by `/clear`. */
	onNewConversation?: () => void;
	/** A runtime change did not start the session; its Resume. */
	runtimeRepair?: ChatRuntimeRepairView;
}) {
	// One line shimmers per pane: the composer's while a launch switches its
	// runtime, otherwise the active turn's.
	return (
		<AgentChatTranscript
			session={session}
			typography={typography}
			renderPending={renderPending}
			onReady={onReady}
			shimmer={!replacing}
			recovery={recovery}
			offersModelPicker={launchSelection !== undefined}
			composerClosed={
				disabled ||
				replacing ||
				launchSelection?.presentation.switching === true
			}
			attachmentTarget={attachmentTarget}
		>
			<AgentTeamLine agentId={session.draftIdentity.agentId} />
			<AgentGoalBar
				key={`${session.draftIdentity.backendProfileId}:${session.draftIdentity.agentId}:${session.draftIdentity.interactionSessionId}`}
				session={session}
				disabled={disabled}
			/>
			<ChatComposer
				session={session}
				paneApi={paneApi}
				disabled={disabled}
				launchSelection={launchSelection}
				replacing={replacing}
				onSubmittingChange={onSubmittingChange}
				onOpenLaunchPane={onOpenLaunchPane}
				attachmentTarget={attachmentTarget}
				shimmer={replacing}
				onNewConversation={onNewConversation}
				runtimeRepair={runtimeRepair}
			/>
		</AgentChatTranscript>
	);
}
