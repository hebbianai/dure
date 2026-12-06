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
import {
	type AgentManagerMoveFailure,
	chooseAgentManagers,
} from "@/lib/agents/agentManagerChoiceState";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import { t } from "@/lib/i18n";
import { showErrorToast } from "@/lib/toast";
import { formatRelativeAge } from "@/lib/ui/relativeAge";

/** What a person reads about agents a move left where they were. */
function moveFailureText(failure: AgentManagerMoveFailure): string {
	const reason =
		failure.reason === "failed"
			? failure.message
			: t(
					failure.reason === "no_backend"
						? "agents.manager.noBackend"
						: "agents.manager.backendOutdated",
				);
	return failure.agentIds.length === 1
		? t("agents.manager.moveFailed", { reason })
		: t("agents.manager.moveManyFailed", {
				n: failure.agentIds.length,
				reason,
			});
}

/** A context menu's entries that put agents under another agent of their
 * project, or back at the top level, all in one change: the person names both
 * sides, and the backend that runs them records it. Likely managers come
 * first; a manager they all share carries the one-of-N mark. Mount it in the
 * menu's content, which Radix mounts only while the menu is open, so a list
 * of rows pays nothing until a right-click. */
export function AgentManagerMenuItems({
	agentIds,
	onMoved,
}: {
	agentIds: readonly string[];
	/** After the agents moved. */
	onMoved?: () => void;
}) {
	const { moving, manager, topLevel, likely, rest } =
		useAgentManagerOptions(agentIds);
	const now = useNowTick();
	const many = moving.length > 1;
	const move = (choice: AgentManagerChoiceV1) => {
		void chooseAgentManagers(moving, choice).then((failures) => {
			for (const failure of failures) showErrorToast(moveFailureText(failure));
		});
		onMoved?.();
	};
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
						{many
							? t("agents.manager.moveManyUnder", { n: moving.length })
							: t("agents.manager.moveUnder")}
					</span>
				</ContextMenuSubTrigger>
				<ContextMenuSubContent className="max-h-[min(20rem,var(--radix-context-menu-content-available-height))] w-72 overflow-y-auto">
					<ContextMenuRadioGroup
						value={manager ?? ""}
						onValueChange={(candidate) => {
							if (candidate === manager) return;
							move({ agentId: candidate });
						}}
					>
						{likely.map(option)}
						{likely.length > 0 && rest.length > 0 && <ContextMenuSeparator />}
						{rest.map(option)}
					</ContextMenuRadioGroup>
				</ContextMenuSubContent>
			</ContextMenuSub>
			{!topLevel && (
				<ContextMenuItem onSelect={() => move({ topLevel: true })}>
					<span className="min-w-0 flex-1 truncate">
						{many
							? t("agents.manager.moveManyToTopLevel", { n: moving.length })
							: t("agents.manager.moveToTopLevel")}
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
