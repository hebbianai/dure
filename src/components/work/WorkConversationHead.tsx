import type { RefObject } from "react";
import { MessageSquarePlus, PanelRight, ScrollText, SquareChevronRight, SquareTerminal, X } from "lucide-react";
import { useAgentManagedSummary } from "@/components/agents/useAgentRelations";
import { IconButton } from "@/components/ui/icon-button";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import { WorkScheduleNotice } from "@/components/work/WorkScheduleNotice";
import { WorkConversationTitle } from "@/components/work/WorkRowMenu";
import { useWorkColumnClose } from "@/components/work/workColumnClose";
import { TeamDecidedCount } from "@/components/team/TeamDecisions";
import { useAgentProjectName, type WorkRow } from "@/components/work/useWorkConversations";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { useStore } from "@/store";
import { t } from "@/lib/i18n";

/** One line: who, in which project, how many of its team work, and the way
 * to its work. With others open beside it, the way to its work is its icon
 * alone, and it closes. */
export function WorkConversationHead({
	row,
	name,
	decided,
	headRef,
	onOpenAbout,
	onOpenTeam,
	onOpenTerminal,
	terminalShown,
	onHideTerminal,
	onShowConversation,
	onOpenShell,
	onShowWork,
	onStartMessage,
}: {
	row: WorkRow;
	name: string;
	/** The project its newest question was asked for: how many decisions
	 * stand for it follows the project's name, and opens them. */
	decided?: string;
	headRef?: RefObject<HTMLElement | null>;
	onOpenAbout?: () => void;
	onOpenTeam?: () => void;
	/** Shows the agent's own terminal; absent for a Chat agent. */
	onOpenTerminal?: () => void;
	/** That terminal shows beside the conversation: the button is pressed, and
	 * another press puts the side back. */
	terminalShown?: boolean;
	onHideTerminal?: () => void;
	/** Goes back from the agent's terminal, while it stands in the
	 * conversation's place. */
	onShowConversation?: () => void;
	/** Opens the person's own shell in the agent's folder. */
	onOpenShell?: () => void;
	onShowWork?: () => void;
	onStartMessage?: () => void;
}) {
	const agent = row.agent?.app;
	const project = useAgentProjectName(agent);
	const resumed = useStore(({ agentRuntimeLaunchPresentation }) => {
		const shown = agent && agentRuntimeLaunchPresentation[agent.id];
		return agent && shown?.resumeFromPreference && shown.ownerKey === agentRuntimePresentationOwnerKey(agent)
			? shown.resumeFromPreference : undefined;
	});
	const close = useWorkColumnClose();
	const working = useAgentManagedSummary(agent?.id ?? "")?.working ?? 0;
	// One button for the terminal; the shell takes its place only for an agent
	// that has none, and is in the title's menu for every other.
	const terminal = onShowConversation
		? {
				slot: "work-show-conversation",
				label: t("agents.nativeChat.conversation"),
				Icon: ScrollText,
				run: onShowConversation,
			}
		: onOpenTerminal
			? {
					slot: "work-open-terminal",
					label: t("work.conversation.openTerminal"),
					Icon: SquareTerminal,
					pressed: terminalShown,
					run: terminalShown && onHideTerminal ? onHideTerminal : onOpenTerminal,
				}
			: onOpenShell && {
					slot: "work-open-shell",
					label: t("work.side.terminal.open"),
					Icon: SquareChevronRight,
					run: onOpenShell,
				};
	const hasActions = working > 0 || terminal || onShowWork || onStartMessage;
	const header = (
		<header
			ref={headRef}
			className="@container/chat flex h-10 shrink-0 items-center gap-2 border-b border-glass-hairline px-2"
		>
			<WorkConversationTitle
				row={row}
				name={name}
				onOpenAbout={onOpenAbout}
				onOpenPane={agent ? () => revealAgent(agent.id) : undefined}
				onOpenTerminal={onOpenTerminal}
				onOpenShell={onOpenShell}
			/>
			{project && <span className="max-w-1/4 shrink-0 truncate text-meta text-muted-foreground">{project}</span>}
			{decided && <TeamDecidedCount project={decided} />}
			{hasActions && (
				<div className="ml-auto flex shrink-0 items-center gap-2">
					{working > 0 && onOpenTeam && (
						<button
							type="button"
							onClick={onOpenTeam}
							className="cursor-pointer rounded-sm px-1.5 py-0.5 text-meta font-medium text-status-run tabular-nums transition-opacity outline-none hover:opacity-80 focus-visible:ring-2 focus-visible:ring-ring/50"
						>
							{t("agents.row.managedWorking", { n: working })}
						</button>
					)}
					{terminal && (
						<ToolbarControl
							data-slot={terminal.slot}
							label={terminal.label}
							icon={<terminal.Icon aria-hidden="true" className="size-3.5" />}
							reveal={0}
							aria-pressed={"pressed" in terminal ? terminal.pressed : undefined}
							className="text-meta aria-pressed:bg-glass-tint-selected aria-pressed:text-foreground"
							onClick={terminal.run}
						>
							{terminal.label}
						</ToolbarControl>
					)}
					{onStartMessage && (
						<ToolbarControl
							label={t("team.sidebar.startDirectMessage")}
							icon={<MessageSquarePlus aria-hidden="true" className="size-3.5" />}
							className="text-meta"
							onClick={onStartMessage}
						>
							{t("team.sidebar.startDirectMessage")}
						</ToolbarControl>
					)}
					{onShowWork && (
						<ToolbarControl
							data-slot="work-show-work"
							label={t("work.conversation.showWork")}
							icon={<PanelRight aria-hidden="true" className="size-3.5" />}
							status={t("work.conversation.showWork")}
							className="text-meta"
							onClick={onShowWork}
						/>
					)}
				</div>
			)}
			{close && (
				<IconButton
					title={t("common.close")}
					className={hasActions ? "-ml-1.5 shrink-0" : "ml-auto shrink-0"}
					onClick={close}
				>
					<X />
				</IconButton>
			)}
		</header>
	);
	return (
		<>
			{header}
			{resumed && (
				<p className="shrink-0 px-3 py-1 text-meta text-muted-foreground">
					{t(resumed === "summary" ? "agents.resumeChoice.usedSummary" : "agents.resumeChoice.usedFull")}
				</p>
			)}
			<WorkScheduleNotice agent={agent} name={name} />
		</>
	);
}
