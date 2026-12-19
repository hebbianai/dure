import { useAgentConversationHistoryActionLease } from "@/components/agents/AgentConversationHistoryControl";
import { useAgentUpdatingTo } from "@/components/agents/useAgentUpdate";
import { PanelStatus } from "@/components/common/PanelStatus";
import type { AgentPanelDockProps } from "@/components/panels/agentPanelContract";
import { NativeAgentPanel } from "@/components/panels/NativeAgentPanel";
import { StructuredAgentPanel } from "@/components/panels/StructuredAgentPanel";
import { useAgentPanelState } from "@/components/panels/useAgentPanelState";
import { useFollowConversationInPane } from "@/components/sessions/useFollowConversation";
import { PaneRehostBoundary } from "@/components/workspace/PaneRehostBoundary";
import { usePaneStatusCard } from "@/components/workspace/usePaneStatusCard";
import { t } from "@/lib/i18n";
import { agentIdFromPaneParameters } from "@/lib/workspace/layout/agentPaneParameters";

/** Agent-pane mount attaches to backend-owned runtime state. Native panes use
 * Hmux directly; Chat panes project the next complete authoritative snapshot
 * when a durable transition finished while their view was disconnected.
 * Either kind shows its status card instead of its live view while the pane
 * is too small to read; this router owns that one size observation. */
export function AgentPanel(props: AgentPanelDockProps) {
	const agentId = agentIdFromPaneParameters(props.params);
	const controller = useAgentPanelState(agentId ?? "", props.api.id);
	const historyActionLease = useAgentConversationHistoryActionLease();
	const statusCard = usePaneStatusCard<HTMLDivElement>();
	const { agent } = controller;
	const updatingTo = useAgentUpdatingTo(agentId ?? "");
	useFollowConversationInPane(agent, props);
	if (!agent) {
		return <PanelStatus>{t("common.unavailable")}</PanelStatus>;
	}
	return (
		<PaneRehostBoundary
			paneId={props.api.id}
			contentSpeaks={statusCard.shown}
			replacement={
				updatingTo === null
					? undefined
					: t("agents.update.paneUpdating", { version: updatingTo })
			}
		>
			<div ref={statusCard.ref} className="h-full min-h-0">
				{/* A pane can come to show another Agent; nothing one Agent's view
				    holds belongs to the next. */}
				{agent.interactionProfile?.kind === "structured_protocol" ? (
					<StructuredAgentPanel
						key={agent.id}
						agent={agent}
						historyActionLease={historyActionLease}
						profile={agent.interactionProfile}
						panelProps={props}
						launchSelection={controller.launchSelection}
						statusCard={statusCard.shown}
						onRuntimeInvalidated={controller.onStructuredRuntimeInvalidated}
						switchCredential={(requestedAgentId, targetCredentialId) =>
							controller.switchAgentCredential(
								requestedAgentId,
								targetCredentialId,
								props.api.id,
							)
						}
						switchToNativeTerminal={
							controller.switchStructuredAgentToNativeTerminal
						}
					/>
				) : (
					<NativeAgentPanel
						key={agent.id}
						agent={agent}
						historyActionLease={historyActionLease}
						backendManaged={controller.backendManaged}
						panelProps={props}
						launchSelection={controller.launchSelection}
						statusCard={statusCard.shown}
						switchCredential={(requestedAgentId, targetCredentialId) =>
							controller.switchAgentCredential(
								requestedAgentId,
								targetCredentialId,
								props.api.id,
							)
						}
						switchToStructuredChat={controller.switchAgentToStructuredChat}
					/>
				)}
			</div>
		</PaneRehostBoundary>
	);
}
