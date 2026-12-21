import { useMemo } from "react";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import { useAgentRevealTargets } from "@/components/agents/useNextUp";
import { WorkBackgroundWork } from "@/components/work/WorkBackgroundWork";
import { WorkConversation } from "@/components/work/WorkConversation";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";
import type { Agent } from "@/types";

/** The Work tab of a conversation's right side (#2651): the agent's session,
 * read-only so there is no second message box beside the conversation. */
export function WorkSideWork({ agent }: { agent: Agent }) {
	const agentIds = useMemo(() => [agent.id], [agent.id]);
	const target = useAgentRevealTargets(agentIds).get(agent.id);
	const title = useAgentTitle(agent);
	const pane = target?.kind === "pane" ? target : undefined;
	const paneOwnerId = pane ? `${pane.desktopId}:${pane.panelId}` : undefined;
	const openLargeWindow = agentSessionWindowTarget(agent)
		? () => void openAgentSessionWindow(agent.id, title, paneOwnerId)
		: undefined;
	return (
		<div data-slot="work-side-work" className="flex min-h-0 flex-1 flex-col">
			<WorkBackgroundWork agent={agent} />
			<WorkConversation
				agent={agent}
				paneId={pane?.panelId}
				onOpenLargeWindow={openLargeWindow}
				readOnly
			/>
		</div>
	);
}
