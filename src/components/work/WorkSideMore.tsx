import { ChevronDown, Expand, Info, MoreHorizontal, SquareChevronRight } from "lucide-react";
import { useAgentTitle } from "@/components/agents/useAgentTitle";
import {
	DropdownMenu,
	DropdownMenuContent,
	DropdownMenuItem,
	DropdownMenuRadioGroup,
	DropdownMenuRadioItem,
	DropdownMenuSeparator,
	DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import { agentSourcePaneOwnerId } from "@/lib/agents/nextUpNavigation";
import { t } from "@/lib/i18n";
import type { WorkSideHeaderTab } from "@/lib/work/workSideState";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";
import type { Agent } from "@/types";

/** What a person opens now and then stands behind one button at the end of
 * the row (#4129). While one of its views is open, the button says which. */
export function WorkSideMore({
	id,
	agent,
	current,
	currentName,
	hasShell,
	onSelect,
	onOpenShell,
}: {
	/** Names the panel while one of its views shows. */
	id: string;
	agent: Agent;
	current?: WorkSideHeaderTab;
	currentName?: string;
	/** The person's shell runs, so it is a view to go back to. */
	hasShell: boolean;
	onSelect: (tab: WorkSideHeaderTab) => void;
	/** Starts that shell; absent where there is no folder for one. */
	onOpenShell?: () => void;
}) {
	const title = useAgentTitle(agent);
	const more = t("work.side.more");
	return (
		<DropdownMenu>
			<DropdownMenuTrigger id={id} asChild>
				<ToolbarControl
					data-slot="work-side-more"
					label={currentName ? `${more}: ${currentName}` : more}
					icon={currentName ? null : <MoreHorizontal className="size-3.5" />}
					status={
						currentName && (
							<>
								{currentName}
								<ChevronDown aria-hidden="true" className="size-3 opacity-60 @max-xs/chat:hidden" />
							</>
						)
					}
					className={
						currentName &&
						"bg-glass-tint-selected text-xs font-medium whitespace-nowrap text-foreground @max-xs/chat:px-1"
					}
				/>
			</DropdownMenuTrigger>
			<DropdownMenuContent aria-labelledby={id} align="end" className="w-max min-w-44">
				<DropdownMenuRadioGroup
					value={current ?? ""}
					onValueChange={(tab) => onSelect(tab as WorkSideHeaderTab)}
				>
					<DropdownMenuRadioItem value="about">
						<Info /> {t("work.side.tab.about")}
					</DropdownMenuRadioItem>
					{hasShell && (
						<DropdownMenuRadioItem value="terminal">
							<SquareChevronRight /> {t("work.side.tab.terminal")}
						</DropdownMenuRadioItem>
					)}
				</DropdownMenuRadioGroup>
				{((!hasShell && onOpenShell) || agentSessionWindowTarget(agent)) && <DropdownMenuSeparator />}
				{!hasShell && onOpenShell && (
					<DropdownMenuItem onSelect={onOpenShell}>
						<SquareChevronRight /> {t("work.side.terminal.open")}
					</DropdownMenuItem>
				)}
				{agentSessionWindowTarget(agent) && (
					<DropdownMenuItem
						onSelect={() => void openAgentSessionWindow(agent.id, title, agentSourcePaneOwnerId(agent.id))}
					>
						<Expand /> {t("terminal.largeView.open")}
					</DropdownMenuItem>
				)}
			</DropdownMenuContent>
		</DropdownMenu>
	);
}
