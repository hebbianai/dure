import { ActivityDot } from "@/components/agents/StatusBits";
import {
	type AgentManagerOption,
	useAgentManagerOptions,
} from "@/components/agents/useAgentManagerOptions";
import { useNowTick } from "@/components/spaces/useNowTick";
import {
	ContextMenuItem,
	ContextMenuRadioGroup,
	ContextMenuRadioItem,
	ContextMenuSeparator,
	ContextMenuSub,
	ContextMenuSubContent,
	ContextMenuSubTrigger,
} from "@/components/ui/context-menu";
import { setAgentManagerChoice } from "@/lib/agents/agentManagerChoiceState";
import { t } from "@/lib/i18n";
import { formatRelativeAge } from "@/lib/ui/relativeAge";

/** A context menu's entries that put an agent under another agent of its
 * project, or back at the top level: the person names both sides. Likely
 * managers come first; the current one carries the one-of-N mark. Mount it in
 * the menu's content, which Radix mounts only while the menu is open, so a
 * list of rows pays nothing until a right-click. */
export function AgentManagerMenuItems({ agentId }: { agentId: string }) {
	const { manager, likely, rest } = useAgentManagerOptions(agentId);
	const now = useNowTick();
	const option = (candidate: AgentManagerOption) => (
		<AgentManagerOptionItem
			key={candidate.agentId}
			option={candidate}
			now={now}
		/>
	);
	return (
		<>
			<ContextMenuSub>
				<ContextMenuSubTrigger disabled={likely.length + rest.length === 0}>
					<span className="min-w-0 flex-1 truncate">
						{t("agents.manager.moveUnder")}
					</span>
				</ContextMenuSubTrigger>
				<ContextMenuSubContent className="max-h-[min(20rem,var(--radix-context-menu-content-available-height))] w-72 overflow-y-auto">
					<ContextMenuRadioGroup
						value={manager ?? ""}
						onValueChange={(candidate) => {
							if (candidate === manager) return;
							setAgentManagerChoice(agentId, { agentId: candidate });
						}}
					>
						{likely.map(option)}
						{likely.length > 0 && rest.length > 0 && <ContextMenuSeparator />}
						{rest.map(option)}
					</ContextMenuRadioGroup>
				</ContextMenuSubContent>
			</ContextMenuSub>
			{manager !== undefined && (
				<ContextMenuItem
					onSelect={() => setAgentManagerChoice(agentId, { topLevel: true })}
				>
					<span className="min-w-0 flex-1 truncate">
						{t("agents.manager.moveToTopLevel")}
					</span>
				</ContextMenuItem>
			)}
		</>
	);
}

/** One candidate: its state, its title, and muted, what tells it apart. */
function AgentManagerOptionItem({
	option,
	now,
}: {
	option: AgentManagerOption;
	now: number;
}) {
	const detail = option.detail;
	return (
		<ContextMenuRadioItem value={option.agentId}>
			<ActivityDot activity={option.state} decorative className="shrink-0" />
			<span className="min-w-0 flex-1 truncate">{option.title}</span>
			{detail && (
				<span className="max-w-[45%] min-w-0 shrink truncate text-muted-foreground">
					{detail.kind === "where"
						? detail.text
						: formatRelativeAge(detail.at, now)}
				</span>
			)}
		</ContextMenuRadioItem>
	);
}
