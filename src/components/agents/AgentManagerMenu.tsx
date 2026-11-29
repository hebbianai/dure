import { Check } from "lucide-react";
import { useAgentManagerOptions } from "@/components/agents/useAgentRelations";
import { useAgentRowTitles } from "@/components/agents/useAgentRowFacts";
import {
	ContextMenuItem,
	ContextMenuSub,
	ContextMenuSubContent,
	ContextMenuSubTrigger,
} from "@/components/ui/context-menu";
import { setAgentManagerChoice } from "@/lib/agents/agentManagerChoiceState";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** A context menu's entries that put an agent under another agent of its
 * project, or back at the top level: the person names both sides. Mount it in
 * the menu's content, which Radix mounts only while the menu is open, so a
 * list of rows pays nothing until a right-click. */
export function AgentManagerMenuItems({
	agentId,
	onMoved,
}: {
	agentId: string;
	/** After the person moved it. */
	onMoved?: () => void;
}) {
	const { manager, candidates } = useAgentManagerOptions(agentId);
	const titles = useAgentRowTitles(candidates);
	const move = (choice: AgentManagerChoiceV1) => {
		setAgentManagerChoice(agentId, choice);
		onMoved?.();
	};
	return (
		<>
			<ContextMenuSub>
				<ContextMenuSubTrigger disabled={candidates.length === 0}>
					<span className="min-w-0 flex-1 truncate">
						{t("agents.manager.moveUnder")}
					</span>
				</ContextMenuSubTrigger>
				<ContextMenuSubContent className="max-h-(--radix-context-menu-content-available-height) max-w-72 overflow-y-auto">
					{candidates.map((candidate, index) => (
						<ContextMenuItem
							key={candidate}
							onSelect={() => {
								if (candidate !== manager) move({ agentId: candidate });
							}}
						>
							<Check
								className={cn(
									"size-3 shrink-0",
									candidate !== manager && "opacity-0",
								)}
							/>
							<span className="min-w-0 flex-1 truncate">
								{titles[index] ?? candidate}
							</span>
						</ContextMenuItem>
					))}
				</ContextMenuSubContent>
			</ContextMenuSub>
			{manager !== undefined && (
				<ContextMenuItem onSelect={() => move({ topLevel: true })}>
					<span className="min-w-0 flex-1 truncate">
						{t("agents.manager.moveToTopLevel")}
					</span>
				</ContextMenuItem>
			)}
		</>
	);
}
