import { ChevronDown, Expand, MoreHorizontal, SquareChevronRight } from "lucide-react";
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

/** Overflow actions for the Work side panel header (#4129): personal shell
 * and open-in-large-window. While Shell is active, the button names it. */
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
	const canOpenShell = !hasShell && Boolean(onOpenShell);
	const canOpenLargeWindow = Boolean(agentSessionWindowTarget(agent));
	if (!hasShell && !canOpenShell && !canOpenLargeWindow) return null;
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
								<ChevronDown aria-hidden="true" className="size-3 opacity-60" />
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
				{hasShell && (
					<DropdownMenuRadioGroup
						value={current ?? ""}
						onValueChange={(tab) => onSelect(tab as WorkSideHeaderTab)}
					>
						<DropdownMenuRadioItem value="terminal">
							<SquareChevronRight /> {t("work.side.tab.terminal")}
						</DropdownMenuRadioItem>
					</DropdownMenuRadioGroup>
				)}
				{hasShell && canOpenLargeWindow && <DropdownMenuSeparator />}
				{canOpenShell && onOpenShell && (
					<DropdownMenuItem onSelect={onOpenShell}>
						<SquareChevronRight /> {t("work.side.terminal.open")}
					</DropdownMenuItem>
				)}
				{canOpenLargeWindow && (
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
