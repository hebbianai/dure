import { History } from "lucide-react";
import { useEffect, useRef } from "react";
import { type AgentConversationList, AgentConversationItems } from "@/components/agents/AgentConversationControls";
import { AgentProjectMoveItem } from "@/components/agents/AgentProjectMove";
import { AgentMenuEntry } from "@/components/agents/AgentMenuEntry";
import {
	DropdownMenuSub,
	DropdownMenuSubContent,
	DropdownMenuSubTrigger,
} from "@/components/ui/dropdown-menu";
import type { useWorkConversationHistory } from "@/components/work/useWorkConversationHistory";
import { useWorkAgentProject } from "@/components/work/useWorkConversations";
import { agentProjectMoveWaits, offersAgentProjectMove } from "@/lib/agents/agentProjectMovePort";
import { readAgentProjectMoveRefusal } from "@/lib/agents/agentProjectMoveRefusalRead";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { t } from "@/lib/i18n";
import { agentChangeWaits } from "@/lib/agents/agentRuntimeAtRest";
import type { Agent } from "@/types";

/** The entries the title menu shares with the toolbar of the agent's pane
 * (#4172), whether it has a pane or not. */
export function WorkTitleAgentItems({ agent, history }: { agent: Agent; history: ReturnType<typeof useWorkConversationHistory> }) {
	const project = useWorkAgentProject(agent);
	return (
		<>
			{history && (
				<DropdownMenuSub>
					<DropdownMenuSubTrigger>
						<History /> {t("panels.agent.toolbar.control.conversationHistory")}
					</DropdownMenuSubTrigger>
					<DropdownMenuSubContent className="max-h-[min(24rem,var(--radix-dropdown-menu-content-available-height))] w-80 max-w-[calc(100vw-1rem)] overflow-y-auto">
						<HistoryItems key={agentRuntimePresentationOwnerKey(agent)} {...history} />
					</DropdownMenuSubContent>
				</DropdownMenuSub>
			)}
			<AgentMenuEntry menuId={`work:${agent.id}`} action="goal" />
			{offersAgentProjectMove(agent) && (
				<AgentProjectMoveItem
					agentId={agent.id}
					disabled={agentProjectMoveWaits(agent)}
					disabledTitle={agentChangeWaits(agent) ? t("agents.runtime.finishCredentialSwitchFirst") : undefined}
					readRefusal={() => readAgentProjectMoveRefusal(agent, project)}
				/>
			)}
		</>
	);
}

/** Reads the conversations as they show, for each runtime anew. */
function HistoryItems({ list, load }: { list: AgentConversationList; load(): void }) {
	const first = useRef(load);
	useEffect(() => first.current(), []);
	return <AgentConversationItems {...list} />;
}
