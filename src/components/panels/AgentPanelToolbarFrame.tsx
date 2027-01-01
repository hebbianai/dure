import type { ReactNode } from "react";
import {
	AgentContextMenu,
	type AgentForkPresenter,
} from "@/components/agents/AgentContextMenu";
import { agentPanelSecondaryBarTone } from "@/lib/agents/agentPanelSurfaceTone";
import { t } from "@/lib/i18n";
import { openAgentPanel } from "@/lib/workspace/dock";
import { isMountedPaneOwned } from "@/lib/workspace/pane/paneOwnership";
import type { Agent } from "@/types";

/** Presents a fork in the exact mounted desktop that owns the source pane. */
export function presentForkInAgentPanelDesktop(
	source: { readonly desktopId: string | undefined; readonly panelId: string },
	forkedAgent: Agent,
): void {
	if (
		!source.desktopId ||
		!isMountedPaneOwned({
			desktopId: source.desktopId,
			panelId: source.panelId,
		}) ||
		!openAgentPanel(source.desktopId, forkedAgent)
	) {
		throw new Error(t("workspace.agentWindow.forkPresentationFailed"));
	}
}

/** Shared visual and context-menu authority for Agent work-surface toolbars. */
export function AgentPanelToolbarFrame({
	agent,
	children,
	hmux,
	presentFork,
}: {
	agent: Agent;
	children: ReactNode;
	hmux: boolean;
	presentFork: AgentForkPresenter;
}) {
	const bar = (
		<div
			className={`@container/agent-panel-toolbar flex min-h-8 shrink-0 flex-wrap items-center justify-end gap-x-0.5 border-b px-2 py-1 text-[13px] ${agentPanelSecondaryBarTone(hmux)}`}
			data-agent-panel-toolbar
		>
			{children}
		</div>
	);
	return (
		<AgentContextMenu agent={agent} presentFork={presentFork}>
			{bar}
		</AgentContextMenu>
	);
}
