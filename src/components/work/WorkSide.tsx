import { X } from "lucide-react";
import {
	type KeyboardEvent,
	type ReactNode,
	useCallback,
	useEffect,
	useId,
	useRef,
	useState,
} from "react";
import { useAgentRelations } from "@/components/agents/useAgentRelations";
import { IconButton } from "@/components/ui/icon-button";
import { ToolbarNoticeLine } from "@/components/ui/toolbar-notice";
import { WorkSideAbout } from "@/components/work/WorkSideAbout";
import { WorkSideFiles } from "@/components/work/WorkSideFiles";
import { WorkSideMore } from "@/components/work/WorkSideMore";
import { WorkSideTeam } from "@/components/work/WorkSideTeam";
import {
	WorkSideTerminal,
	WorkSideTerminalActions,
} from "@/components/work/WorkSideTerminal";
import {
	type WorkSideTerminalShown,
	WorkSideWork,
	WorkSideWorkActions,
} from "@/components/work/WorkSideWork";
import { useTeamUnmanagedServerAgents } from "@/components/work/useWorkSideTeam";
import { useWorkHasPersonalTerminal } from "@/components/work/useWorkSideTerminal";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { NativeAgentViewV1 } from "@/lib/agents/chatHandover";
import { setNativeAgentView } from "@/lib/agents/chatHandoverRuntime";
import { t } from "@/lib/i18n";
import { useBackendStarting } from "@/lib/platform/previousBackend";
import type { ConversationKey } from "@/lib/team/teamModel";
import { isUnclaimedEscape } from "@/lib/ui/unclaimedEscape";
import { cn } from "@/lib/utils";
import type { WorkPersonalTerminalTarget } from "@/lib/work/workPersonalTerminal";
import {
	isWorkSideRowTab,
	resolveWorkSideTab,
	stepWorkSideTab,
	type WorkSideHeaderTab,
	type WorkSideTab,
	workSideTabs,
} from "@/lib/work/workSideState";
import type { WorkSidePreviewTarget } from "@/lib/work/workSideStore";
import type { Agent } from "@/types";

const TAB_LABEL_KEY: Readonly<Record<WorkSideHeaderTab, string>> = {
	work: "work.side.tab.work",
	team: "work.side.tab.team",
	files: "work.side.tab.files",
	terminal: "work.side.tab.terminal",
	about: "work.side.tab.about",
};

export interface WorkSideAttentionRequest {
	readonly kind: "work_card" | "terminal";
	readonly token: number;
	/** Answering in the terminal also turns the agent's pane to it. */
	readonly turnsPane?: boolean;
	/** Shows it without taking the keyboard. */
	readonly quiet?: boolean;
}

/** The right side of a Work conversation (#2651): one header aligned with the
 * conversation's head, one close button, and the tabs for this agent's work,
 * team (when it manages others, or could take a server's agents that have no
 * manager), files, and details, replacing the old WorkDetail card beside the
 * conversation. */
export function WorkSide({
	rowKey,
	agent,
	conversation,
	personalTerminalTarget,
	hasWork = true,
	hasFiles = true,
	review,
	tab: remembered,
	previewFile = null,
	attentionRequest,
	showDialog,
	onSelectTab: selectTab,
	onShowConversation,
	onTerminalShown,
	onOpenShell,
	onOpenFilePreview,
	onClearFilePreview,
	onClose,
}: {
	rowKey?: string;
	agent: Agent;
	conversation?: ConversationKey;
	personalTerminalTarget?: WorkPersonalTerminalTarget;
	/** Hide the Work tab when the main column already renders the agent's native session. */
	hasWork?: boolean;
	/** Hide the Files tab when there is no Work conversation to extract files from. */
	hasFiles?: boolean;
	review?: ReactNode;
	tab: WorkSideTab;
	previewFile?: WorkSidePreviewTarget | null;
	/** Explicit request from clicking an attention mark in the conversation to
	 * show either the top interactive card or the focused in-place terminal. */
	attentionRequest?: WorkSideAttentionRequest;
	/** A live Host dialog temporarily shows the terminal without a focus or preference change. */
	showDialog?: boolean;
	onSelectTab: (tab: WorkSideTab) => void;
	/** The person turned the Work tab back to its conversation. */
	onShowConversation?: () => void;
	/** Whether the Work tab shows the agent's terminal now. Keep it stable. */
	onTerminalShown?: (shown: WorkSideTerminalShown | undefined) => void;
	/** Starts the person's own shell in the agent's folder. */
	onOpenShell?: () => void;
	onOpenFilePreview?: (target: WorkSidePreviewTarget) => void;
	onClearFilePreview?: () => void;
	onClose: () => void;
}) {
	const teamCount = useAgentRelations().managedBy(agent.id).length;
	const unmanagedOnServers = useTeamUnmanagedServerAgents(agent.id).length;
	const hasTeam = teamCount > 0 || unmanagedOnServers > 0;
	const backendStarting = useBackendStarting(agentBackendProfileId(agent));
	const hasPersonalTerminal = useWorkHasPersonalTerminal(rowKey);
	const hasTerminal = Boolean(
		rowKey && (hasPersonalTerminal || remembered === "terminal"),
	);
	const available = workSideTabs({ hasWork, hasTeam, hasFiles, hasTerminal });
	const showingReview = remembered === "review" && Boolean(review);
	const active = resolveWorkSideTab(remembered, available);
	const tabs = available.filter(isWorkSideRowTab);
	const inMore = showingReview || isWorkSideRowTab(active) ? undefined : active;
	const [noticeLine, setNoticeLine] = useState<HTMLElement | null>(null);
	const baseId = useId();
	const tabRefs = useRef<
		Partial<Record<WorkSideHeaderTab, HTMLButtonElement | null>>
	>({});
	const [chosenView, setWorkNativeView] = useState<
		NativeAgentViewV1 | undefined
	>(() =>
		attentionRequest?.kind === "terminal"
			? "terminal"
			: attentionRequest?.kind === "work_card"
				? "conversation"
				: undefined,
	);
	const workNativeView = showDialog ? "terminal" : chosenView;
	const [workTransitioning, setWorkTransitioning] = useState(false);
	const [terminalAlone, setTerminalAlone] = useState(false);
	const reportTerminal = useCallback(
		(shown: WorkSideTerminalShown | undefined) => {
			setTerminalAlone(shown === "alone");
			onTerminalShown?.(shown);
		},
		[onTerminalShown],
	);

	// Reset transient Work-tab view override when switching to another agent,
	// while keeping it across a Chat → Terminal transition for the same agent.
	useEffect(() => {
		void agent.id;
		setWorkNativeView(
			attentionRequest?.kind === "terminal"
				? "terminal"
				: attentionRequest?.kind === "work_card"
					? "conversation"
					: undefined,
		);
		setWorkTransitioning(false);
	}, [agent.id]);

	useEffect(() => {
		if (!attentionRequest) return;
		if (attentionRequest.kind === "terminal") {
			if (attentionRequest.turnsPane) setNativeAgentView(agent.id, "terminal");
			setWorkNativeView("terminal");
		} else {
			setWorkNativeView("conversation");
		}
	}, [agent.id, attentionRequest?.token]);

	const selectView = (view: NativeAgentViewV1) => {
		setWorkNativeView(view);
		if (view === "conversation") onShowConversation?.();
	};
	const focusToken = attentionRequest?.quiet ? undefined : attentionRequest?.token;

	const onAsideKeyDown = (event: KeyboardEvent<HTMLElement>) => {
		if (!isUnclaimedEscape(event.nativeEvent)) return;
		event.preventDefault();
		onClose();
	};

	const onTabKeyDown = (event: KeyboardEvent<HTMLButtonElement>, tab: WorkSideHeaderTab) => {
		const next = stepWorkSideTab(tab, tabs, event.key);
		if (!next) return;
		event.preventDefault();
		selectTab(next);
		tabRefs.current[next]?.focus();
	};

	const tabId = (tab: WorkSideHeaderTab) => `${baseId}-tab-${tab}`;
	const panelId = `${baseId}-panel-${showingReview ? "review" : active}`;

	return (
		<aside
			data-slot="work-side"
			aria-label={t("work.side.label")}
			tabIndex={-1}
			onKeyDown={onAsideKeyDown}
			className="flex min-h-0 w-[clamp(19rem,45%,28rem)] shrink-0 flex-col border-l border-glass-hairline outline-none"
		>
			<ToolbarNoticeLine value={noticeLine}>
			{/* Nothing here scrolls, is cut or wraps, down to the panel's 304 px (#4129). */}
			<header className="@container/chat flex h-10 shrink-0 items-center border-b border-glass-hairline pr-2 pl-3">
				{tabs.length > 0 && (
				<div
					role="tablist"
					aria-label={t("work.side.tabsLabel")}
					className="mr-1 flex shrink-0 items-center gap-1 @max-sm/chat:mr-0.5 @max-sm/chat:gap-0.5 @max-xs/chat:-ml-2 @max-xs/chat:gap-0"
				>
					{tabs.map((tab, index) => {
						const selected = !showingReview && tab === active;
						return (
							<button
								key={tab}
								ref={(element) => {
									tabRefs.current[tab] = element;
								}}
								id={tabId(tab)}
								type="button"
								role="tab"
								aria-selected={selected}
								aria-controls={selected ? panelId : undefined}
								tabIndex={selected || ((showingReview || inMore) && index === 0) ? 0 : -1}
								onClick={() => selectTab(tab)}
								onKeyDown={(event) => onTabKeyDown(event, tab)}
								className={cn(
									"inline-flex h-6 items-center gap-1 rounded-md px-2 text-xs font-medium whitespace-nowrap transition-colors outline-none focus-visible:ring-2 focus-visible:ring-ring/50 @max-sm/chat:px-1.5 @max-xs/chat:px-1",
									selected
										? "bg-glass-tint-selected text-foreground"
										: "text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground",
								)}
							>
								{t(TAB_LABEL_KEY[tab])}
								{tab === "team" && teamCount > 0 && (
									<span
										data-slot="work-side-team-count"
										aria-hidden="true"
										className="text-meta font-normal text-muted-foreground tabular-nums"
									>
										{teamCount}
									</span>
								)}
							</button>
						);
					})}
				</div>
				)}
				<div className="flex flex-1 shrink-0 items-center gap-1 @max-sm/chat:gap-0.5 @max-xs/chat:-mr-1 @max-xs/chat:gap-0">
					{tabs.length > 0 && <div className="flex-1" />}
					{!showingReview && active === "work" && (
						<WorkSideWorkActions
							agent={agent}
							nativeView={workNativeView}
							transitioning={workTransitioning}
							onSelectNativeView={selectView}
							onTransitioningChange={setWorkTransitioning}
							terminalAlone={terminalAlone}
						/>
					)}
					{!showingReview && active === "terminal" && rowKey && (
						<WorkSideTerminalActions
							rowKey={rowKey}
							agentSessionId={agent.sessionId}
							target={personalTerminalTarget}
						/>
					)}
					<WorkSideMore
						id={`${baseId}-more`}
						agent={agent}
						current={inMore}
						currentName={inMore && t(TAB_LABEL_KEY[inMore])}
						hasShell={hasTerminal}
						onSelect={selectTab}
						onOpenShell={onOpenShell}
					/>
					{tabs.length === 0 && <div className="flex-1" />}
					<IconButton title={t("common.close")} onClick={onClose}>
						<X />
					</IconButton>
				</div>
			</header>
			<div
				ref={setNoticeLine}
				className="flex shrink-0 flex-wrap items-center gap-x-2 border-b border-glass-hairline px-3 py-1 empty:hidden"
			/>
			</ToolbarNoticeLine>
			<div
				id={panelId}
				role="tabpanel"
				aria-labelledby={showingReview ? undefined : inMore ? `${baseId}-more` : tabId(active)}
				aria-label={showingReview ? t("work.review.open") : undefined}
				className="flex min-h-0 flex-1 flex-col overflow-hidden"
			>
				{showingReview ? (
					review
				) : active === "work" ? (
					<WorkSideWork
						agent={agent}
						nativeView={workNativeView}
						transitioning={workTransitioning}
						onSelectNativeView={selectView}
						onTerminalShown={reportTerminal}
						focusCardToken={
							attentionRequest?.kind === "work_card" ? focusToken : undefined
						}
						focusTerminalToken={
							attentionRequest?.kind === "terminal" ? focusToken : undefined
						}
					/>
				) : active === "team" ? (
					<WorkSideTeam agent={agent} />
				) : active === "files" ? (
					<WorkSideFiles
						conversation={conversation}
						starting={backendStarting}
						previewFile={previewFile}
						onOpenFilePreview={onOpenFilePreview}
						onClearFilePreview={onClearFilePreview}
					/>
				) : active === "terminal" && rowKey ? (
					<WorkSideTerminal
						rowKey={rowKey}
						agentSessionId={agent.sessionId}
						target={personalTerminalTarget}
					/>
				) : (
					<WorkSideAbout agent={agent} />
				)}
			</div>
		</aside>
	);
}
