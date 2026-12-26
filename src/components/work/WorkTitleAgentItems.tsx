import { History } from "lucide-react";
import type { ReactNode } from "react";
import { AgentConversationItems } from "@/components/agents/AgentConversationControls";
import { AgentProjectMoveItem, useAgentProjectMove } from "@/components/agents/AgentProjectMove";
import {
	DropdownMenuSub,
	DropdownMenuSubContent,
	DropdownMenuSubTrigger,
} from "@/components/ui/dropdown-menu";
import { useWorkConversationHistory } from "@/components/work/useWorkConversationHistory";
import { useWorkAgentProject } from "@/components/work/useWorkConversations";
import {
	agentProjectMoveWaits,
	localAgentProjectMovePort,
	offersAgentProjectMove,
} from "@/lib/agents/agentProjectMovePort";
import { readAgentProjectMoveRefusal } from "@/lib/agents/agentProjectMoveRefusalRead";
import { t } from "@/lib/i18n";
import type { Agent } from "@/types";

/** The entries only the title menu has of what an agent's pane has in its
 * toolbar (#4172), and the dialog that stays once the menu closes. */
export function useWorkTitleAgentItems(agent: Agent, rowKey: string): { items: ReactNode; dialog: ReactNode } {
	const project = useWorkAgentProject(agent);
	const history = useWorkConversationHistory(agent, rowKey);
	const move = useAgentProjectMove({
		port: localAgentProjectMovePort(agent.id),
		disabled: agentProjectMoveWaits(agent),
		disabledTitle: agent.pendingCredentialSwitch
			? t("agents.runtime.finishCredentialSwitchFirst")
			: undefined,
		readRefusal: () => readAgentProjectMoveRefusal(agent, project),
	});
	const moves = offersAgentProjectMove(agent);
	return {
		items: (
			<>
				{history && (
					<DropdownMenuSub onOpenChange={(open) => open && history.load()}>
						<DropdownMenuSubTrigger>
							<History /> {t("panels.agent.toolbar.control.conversationHistory")}
						</DropdownMenuSubTrigger>
						<DropdownMenuSubContent className="max-h-[min(24rem,var(--radix-dropdown-menu-content-available-height))] w-80 max-w-[calc(100vw-1rem)] overflow-y-auto">
							<AgentConversationItems {...history.list} />
						</DropdownMenuSubContent>
					</DropdownMenuSub>
				)}
				{moves && <AgentProjectMoveItem move={move} />}
			</>
		),
		dialog: moves && move.dialog,
	};
}
