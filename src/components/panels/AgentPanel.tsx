import { useAgentConversationHistoryActionLease } from "@/components/agents/AgentConversationHistoryControl";
import { useAgentUpdatingLine } from "@/components/agents/useAgentUpdate";
import { useFinishAgentRestart } from "@/components/agents/useFinishAgentRestart";
import { Button } from "@/components/ui/button";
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
	const finish = useFinishAgentRestart(agent, props.api.id);
	const updating = useAgentUpdatingLine(agentId ?? "", props.api.id);
	useFollowConversationInPane(agent, props);
	if (!agent) {
		return <PanelStatus>{t("common.unavailable")}</PanelStatus>;
	}
	return (
		<PaneRehostBoundary
			pane={props.api}
			contentSpeaks={statusCard.shown && !finish?.ready}
			replacementAction={finish?.ready && (
				<Button type="button" variant="outline" size="sm" className="text-foreground" onClick={finish.finish} disabled={finish.busy}>
					{t("agents.restart.action")}
				</Button>
			)}
			replacement={updating ?? undefined}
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
						switchCredential={(requestedAgentId, targetCredentialId, options) =>
							controller.switchAgentCredential(
								requestedAgentId,
								targetCredentialId,
								props.api.id,
								options,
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
						switchCredential={(requestedAgentId, targetCredentialId, options) =>
							controller.switchAgentCredential(
								requestedAgentId,
								targetCredentialId,
								props.api.id,
								options,
							)
						}
						switchToStructuredChat={controller.switchAgentToStructuredChat}
					/>
				)}
			</div>
		</PaneRehostBoundary>
	);
}
