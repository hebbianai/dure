import { ActivityDot, activityLabel } from "@/components/agents/StatusBits";
import {
	type AgentManagerOption,
	useAgentManagerOptions,
} from "@/components/agents/useAgentManagerOptions";
import { useAgentServerName } from "@/components/agents/useAgentRowFacts";
import { useNowTick } from "@/components/spaces/useNowTick";
import {
	ContextMenuItem,
	ContextMenuLabel,
	ContextMenuRadioGroup,
	ContextMenuRadioItem,
	ContextMenuSeparator,
	ContextMenuSub,
	ContextMenuSubContent,
	ContextMenuSubTrigger,
} from "@/components/ui/context-menu";
import { chooseAgentManagers } from "@/lib/agents/agentManagerChoiceState";
import { reportAgentManagerMoveFailures } from "@/lib/agents/agentManagerMoveReport";
import type { AgentManagerChoiceV1 } from "@/lib/agents/relations/agentManagerChoice";
import { t } from "@/lib/i18n";
import { formatRelativeAge } from "@/lib/ui/relativeAge";

/** A context menu's entries that put agents under another agent of their
 * project, at the top level, or back under the parent each one's Run
 * recorded, all in one change: the person names both sides, and the backend
 * that runs them records it. Likely managers come first; a manager they all
 * share carries the one-of-N mark. A server's agents can also go under this
 * computer's, which only changes where they are listed, and the menu says so.
 * Where it lists both, each group is headed by its computer.
 * Mount it in the menu's content, which Radix mounts only while the menu is
 * open, so a list of rows pays nothing until a right-click. */
export function AgentManagerMenuItems({
	agentIds,
	onMoved,
}: {
	agentIds: readonly string[];
	/** After the agents moved. */
	onMoved?: () => void;
}) {
	const { moving, manager, topLevel, overridden, likely, rest, here } =
		useAgentManagerOptions(agentIds);
	const server = useAgentServerName(moving[0] ?? "");
	const now = useNowTick();
	const many = moving.length > 1;
	const onServer = likely.length + rest.length > 0;
	const move = (choice: AgentManagerChoiceV1) => {
		void chooseAgentManagers(moving, choice).then(
			reportAgentManagerMoveFailures,
		);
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
				<ContextMenuSubTrigger disabled={!onServer && here.length === 0}>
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
						{onServer && here.length > 0 && (
							<ContextMenuLabel className="break-words">
								{server}
							</ContextMenuLabel>
						)}
						{likely.map(option)}
						{likely.length > 0 && rest.length > 0 && <ContextMenuSeparator />}
						{rest.map(option)}
						{here.length > 0 && (
							<>
								{onServer && <ContextMenuSeparator />}
								<ContextMenuLabel>
									{t("common.backend.thisComputer")}
									<span className="block font-normal text-muted-foreground">
										{t("agents.manager.listedOnly")}
									</span>
								</ContextMenuLabel>
								{here.map(option)}
							</>
						)}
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
			{overridden && (
				<ContextMenuItem onSelect={() => move({ runParent: true })}>
					<span className="min-w-0 flex-1 truncate">
						{many
							? t("agents.manager.moveManyBack", { n: moving.length })
							: t("agents.manager.moveBack")}
					</span>
				</ContextMenuItem>
			)}
		</>
	);
}

/** One candidate: its state, its title, and muted, its state in words and what
 * tells it apart so needs-you and waiting never rely on colour alone. */
function AgentManagerOptionItem({
	option,
	now,
}: {
	option: AgentManagerOption;
	now: number;
}) {
	const detail = option.detail;
	const detailText = detail
		? detail.kind === "where"
			? detail.text
			: formatRelativeAge(detail.at, now)
		: undefined;
	const meta = [
		option.state ? activityLabel(option.state) : undefined,
		detailText,
	]
		.filter(Boolean)
		.join(" · ");
	return (
		<ContextMenuRadioItem value={option.agentId}>
			<ActivityDot activity={option.state} decorative className="shrink-0" />
			<span className="min-w-0 flex-1 truncate">{option.title}</span>
			{meta && (
				<>
					{" "}
					<span className="max-w-[50%] min-w-0 shrink truncate text-muted-foreground">
						{meta}
					</span>
				</>
			)}
		</ContextMenuRadioItem>
	);
}
