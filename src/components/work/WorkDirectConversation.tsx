import { AgentLoadInMainConversation } from "@/components/agents/chat/AgentLoadLine";
import { WorkAgentLoad } from "@/components/work/WorkAgentLoad";
import { undelivered } from "@/lib/work/failedStart";
import { useFailedStart } from "@/lib/work/failedStartStore";
import { useClockValue } from "@/components/spaces/useNowTick";
import { offerStands, startNote, startNoteReset } from "@/lib/work/startPlaceNotice";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { MessageSquarePlus, PanelRight, ScrollText, SquareChevronRight, SquareTerminal, X } from "lucide-react";
import {
	createContext,
	type ReactNode,
	type RefObject,
	useCallback,
	useContext,
	useEffect,
	useLayoutEffect,
	useMemo,
	useReducer,
	useRef,
	useState,
	useSyncExternalStore,
} from "react";
import { flushSync } from "react-dom";
import { KeptClear } from "@/components/agents/chat/ChatComposerShell";
import { ChatFileLinks } from "@/components/agents/chat/ChatFileLinks";
import { useAgentManagedSummary } from "@/components/agents/useAgentRelations";
import { useChatContentTypography } from "@/components/agents/chat/useChatContentTypography";
import { useAgentRevealTargets } from "@/components/agents/useNextUp";
import { PaneEmptyState } from "@/components/common/PaneEmptyState";
import { FileDropArea } from "@/components/files/FileDropArea";
import { useFollowConversationInWork } from "@/components/sessions/useFollowConversation";
import {
	TeamChannelsProvider,
	useOptionalTeamChannels,
	useTeamChannels,
} from "@/components/team/TeamChannelsContext";
import { TeamAgentNow } from "@/components/team/TeamAgentNow";
import { TeamAttachmentPreviewProvider } from "@/components/team/TeamAttachments";
import { TeamComposer } from "@/components/team/TeamComposer";
import { TeamDecidedCount, TeamDecisionsProvider } from "@/components/team/TeamDecisions";
import { TeamTimeline } from "@/components/team/TeamTimeline";
import { useReadingMark } from "@/components/team/useReadingMark";
import { useTellChatView } from "@/components/team/useTellChatView";
import { IconButton } from "@/components/ui/icon-button";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import { WorkGiveSecret } from "@/components/work/WorkGiveSecret";
import { partyAgentId } from "@/lib/work/conversationList";
import { WorkAgentAsks, WorkReviewAsks } from "@/components/work/WorkAgentAsks";
import { useWorkAgentStepsRow } from "@/components/work/WorkAgentSteps";
import { WorkBackgroundWork } from "@/components/work/WorkBackgroundWork";
import { WorkConversation } from "@/components/work/WorkConversation";
import { WorkConversationArea } from "@/components/work/WorkConversationArea";
import { WorkFirstBox, WorkConversationAway, WorkConversationEmpty, WorkConversationWait } from "@/components/work/WorkConversationWait";
import { WorkScheduleNotice } from "@/components/work/WorkScheduleNotice";
import { WorkFailedStart } from "@/components/work/WorkFailedStart";
import { WorkConversationTitle } from "@/components/work/WorkRowMenu";
import { useWorkAnswerAsked } from "@/components/work/useWorkAnswerAsked";
import { useWorkReview } from "@/components/work/WorkReview";
import { WorkSide, type WorkSideAttentionRequest } from "@/components/work/WorkSide";
import type { WorkSideTab } from "@/lib/work/workSideState";
import type { WorkSideTerminalShown } from "@/components/work/WorkSideWork";
import { WorkCloudOffer } from "@/components/work/WorkCloudOffer";
import { WorkStartedBanner } from "@/components/work/WorkStartedBanner";
import { WorkFirstDraftLeftover, WorkWriteFirst } from "@/components/work/WorkWriteFirst";
import { useWorkAttentionRouting } from "@/components/work/useWorkSideWork";
import { useWorkPersonalShell } from "@/components/work/useWorkSideTerminal";
import { useWorkAgentFileContext } from "@/components/work/useWorkFileMentions";
import { useWorkColumnClose } from "@/components/work/workColumnClose";
import {
	useAgentProjectName,
	useBackendAgents,
	useRowName,
	type WorkRow,
} from "@/components/work/useWorkConversations";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { t } from "@/lib/i18n";
import type { NativeSearchFileContext } from "@/lib/search/nativeSearchCatalog";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { giveKept, keptFor } from "@/lib/ipc/keptValues";
import { secretCalls } from "@/lib/ipc/personalWorkspace";
import { channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createSecretActions } from "@/lib/team/client/secretActions";
import type { TeamClient } from "@/lib/team/client/teamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import type { WorkspaceFiles } from "@/lib/team/client/workspaceFiles";
import { followDeliveryWait, hasDeliveryWait, hasUnansweredReceipt } from "@/lib/team/deliveryWait";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { askedProject, type ProjectDecisions } from "@/lib/team/projectDecisions";
import { shareReadMarks } from "@/lib/team/readMarkSharing";
import { liveDirectAgentId } from "@/lib/team/recentConversations";
import { conversationKey, conversationOf, type TeamListedConversation, type TeamParty, type SecretSupport } from "@/lib/team/teamModel";
import { timelineRows } from "@/lib/team/timelineRows";
import { directConversationActions } from "@/lib/work/directConversationSource";
import { grantedBetweenTwo, withAppAgents, withBackend, withParties } from "@/lib/work/directConversationView";
import { useWorkSideStore, type WorkSidePreviewTarget } from "@/lib/work/workSideStore";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";
import type { Agent } from "@/types";

/** Work's conversation with the agent or its first-write view (#2651). */
export function WorkDirectConversation({
	row,
	reading = false,
}: {
	row: WorkRow | undefined;
	/** The conversation asked for is still read. */
	reading?: boolean;
}) {
	const name = useRowName(row);
	if (!row) return reading ? <WorkConversationWait /> : <PaneEmptyState title={t("work.list.empty")} />;
	const agent = row.agent;
	if (row.child) return (
		<WorkConversationArea rowKey={row.key} sideOpen={false}>
			<section className="flex min-w-0 flex-1 flex-col overflow-y-auto">
				<div className="m-auto w-full max-w-lg py-4"><WorkFailedStart row={row} name={name} line={null} /></div>
			</section>
		</WorkConversationArea>
	);
	if (!row.direct && agent) return (
		<WorkFirstBox
			key={row.key}
			agent={agent}
			work={(startMessage) => <AgentWork row={row} agent={agent.app} name={name} startMessage={startMessage} />}
			write={(terminal) => <ConversationArea row={row} name={name} writeInTerminal={terminal} />}
		/>
	);
	return <ConversationArea row={row} name={name} />;
}

/** Mounted per Agent so a continuation noticed after this row opened moves
 * the selection along to it. */
function WorkConversationFollow({ agent }: { agent: Agent }) {
	useFollowConversationInWork(agent);
	return null;
}

/** The agent's conversation or first draft, and its work beside it. */
function ConversationArea({ row, name, writeInTerminal }: { row: WorkRow; name: string; writeInTerminal?: boolean }) {
	const agent = row.agent?.app;
	const { currentRoute: attentionRoute, routeFor: attentionRouteFor, dialog, ended, now } =
		useWorkAttentionRouting(agent);
	const selected = useWorkConversationStore((state) => state.selected === row.key);
	const remembered = useWorkSideStore((state) => state.byRow.get(row.key));
	const showDialog =
		selected &&
		!!dialog &&
		remembered?.dismissedDialog !== dialog &&
		(!remembered?.open || remembered.tab === "work");
	const side = showDialog ? { open: true, tab: "work" as const } : remembered;
	const previewFile = useWorkSideStore((state) => state.previewByRow.get(row.key) ?? null);
	const { listed, readAgain, ready } = useListedConversation(row.direct?.conversation);
	const review = useWorkReview(row, ready ? listed : undefined, !!side?.open && side.tab === "review");
	const openSideTab = useWorkSideStore((state) => state.openTab);
	const openFilePreview = useWorkSideStore((state) => state.openFilePreview);
	const clearFilePreview = useWorkSideStore((state) => state.clearFilePreview);
	const closeSide = useWorkSideStore((state) => state.close);
	const source = useOptionalTeamChannels();
	const headRef = useRef<HTMLElement>(null);
	const [attentionRequest, setAttentionRequest] = useState<
		WorkSideAttentionRequest | undefined
	>(undefined);
	const [terminalShown, setTerminalShown] = useState<WorkSideTerminalShown>();
	/** What the side showed before the terminal came, until the person turns
	 * it to something else. */
	const beforeTerminal = useRef<{ open: boolean; tab: WorkSideTab } | undefined>(undefined);
	useLayoutEffect(() => {
		void row.key;
		setAttentionRequest(undefined);
		beforeTerminal.current = undefined;
	}, [row.key]);
	const requests = useRef(0);
	/** Shows what was asked for in the side panel's Work tab, once. */
	const requestInSide = useCallback(
		(request: Omit<WorkSideAttentionRequest, "token">, tabStays = false) => {
			if (request.kind === "terminal" && !terminalShown) {
				const { open = false, tab = "work" } = useWorkSideStore.getState().byRow.get(row.key) ?? {};
				beforeTerminal.current = tabStays ? undefined : { open, tab };
			}
			if (request.kind !== "terminal") beforeTerminal.current = undefined;
			if (!tabStays) openSideTab(row.key, "work");
			requests.current += 1;
			setAttentionRequest({ ...request, token: requests.current });
		},
		[openSideTab, row.key, terminalShown],
	);
	// The agent's first message changed the column to this conversation: the
	// terminal the person had opened in its place goes on beside it. In the
	// commit that takes the column away, so the keyboard goes along.
	useLayoutEffect(() => {
		const { byRow, columnTerminals, setColumnTerminal } = useWorkSideStore.getState();
		const keyboard = columnTerminals.get(row.key);
		if (keyboard === undefined) return;
		setColumnTerminal(row.key, undefined);
		// Typing elsewhere goes on there, and another tab stays in front.
		const beside = byRow.get(row.key);
		requestInSide({ kind: "terminal", quiet: !keyboard }, !keyboard && !!beside?.open);
	}, [requestInSide, row.key]);
	const closeSideAndFocusTrigger = useCallback(() => {
		flushSync(() => {
			beforeTerminal.current = undefined;
			setAttentionRequest(undefined);
			closeSide(row.key, dialog);
		});
		headRef.current?.querySelector<HTMLButtonElement>('[data-slot="work-show-work"]')?.focus();
	}, [closeSide, row.key, dialog]);
	const organization = source?.snapshot.organizations[0]?.id;
	const activeConversation =
		organization !== undefined && row.direct
			? conversationKey(organization, row.direct.conversation)
			: undefined;
	const fileContext = useWorkAgentFileContext(agent, row.direct);
	const shell = useWorkPersonalShell(row);
	const showWork = agent ? () => openSideTab(row.key, "work") : undefined;
	// To answer the agent, its pane turns to the terminal too; a look at it
	// leaves the pane as the person set it.
	const answerInTerminal = useCallback(
		() => requestInSide({ kind: "terminal", turnsPane: true }),
		[requestInSide],
	);
	useWorkAnswerAsked(row.key, ended ? undefined : agent, answerInTerminal);
	const openOwnTerminal =
		agent && runsInTerminal(agent) && !ended ? () => requestInSide({ kind: "terminal" }) : undefined;
	const hideOwnTerminal = () => {
		const { open, tab } = beforeTerminal.current ?? { open: true, tab: "work" };
		beforeTerminal.current = undefined;
		// With no conversation to go back to there, only closing takes it away.
		if (!open || (tab === "work" && (showDialog || terminalShown === "alone"))) {
			setAttentionRequest(undefined);
			closeSide(row.key, dialog);
			return;
		}
		requestInSide({ kind: "work_card", quiet: true });
		openSideTab(row.key, tab);
	};
	const workShown = !!side?.open && side.tab === "work";
	const openAttention = useMemo(() => {
		if (!agent || attentionRoute.kind === "none" || (attentionRoute.kind === "terminal" && terminalShown)) return undefined;
		if (attentionRoute.kind === "show_work" && workShown) return undefined;
		return (clickedDisplay: AgentDisplayState) => {
			const route = attentionRouteFor(clickedDisplay);
			if (route.kind === "work_card") {
				requestInSide({ kind: "work_card" });
				return;
			}
			if (route.kind === "terminal") {
				answerInTerminal();
				return;
			}
			if (route.kind === "show_work") openSideTab(row.key, "work");
			if (route.kind === "reveal_pane") revealAgent(agent.id);
		};
	}, [
		agent,
		attentionRoute.kind, terminalShown, workShown,
		attentionRouteFor,
		openSideTab, row.key,
		requestInSide,
		answerInTerminal,
	]);
	const sideShowsTopCard = Boolean(
		agent &&
			side?.open &&
			side.tab === "work" &&
			attentionRoute.kind === "work_card" &&
			attentionRequest?.kind !== "terminal",
	);
	const previewInSide = useMemo(
		() =>
			agent
				? (target: WorkSidePreviewTarget) => openFilePreview(row.key, target)
				: null,
		[agent, openFilePreview, row.key],
	);
	return (
		<WorkConversationArea rowKey={row.key} sideOpen={!!agent && !!side?.open} dialog={dialog} openWork={openAttention} openTerminal={openOwnTerminal}>
			{agent && <WorkConversationFollow key={agent.id} agent={agent} />}
			<section
				data-work-agent={agent?.id}
				className="flex min-h-0 min-w-0 flex-1 flex-col"
			>
				<WorkConversationHead
					row={row}
					name={name}
					decided={askedProject(activeConversation && source?.snapshot.messages.get(activeConversation))}
					headRef={headRef}
					onOpenAbout={agent ? () => openSideTab(row.key, "about") : undefined}
					onOpenTeam={agent ? () => openSideTab(row.key, "team") : undefined}
					onOpenTerminal={openOwnTerminal}
					terminalShown={terminalShown !== undefined}
					onHideTerminal={hideOwnTerminal}
					onOpenShell={agent ? shell.open : undefined}
					onShowWork={side?.open ? undefined : showWork}
				/>
				{row.direct ? (
					// What the agent wrote opens the files it names, as its Chat does.
					<ChatFileLinks agent={agent}>
						<TeamAttachmentPreviewProvider onPreview={previewInSide}>
							{listed ? (
								<DirectTimeline
									row={row}
									profile={row.direct.source.profile}
									listed={listed}
									name={name}
									// Keep the card once: at the top of the side panel while its Work tab shows it, else here.
									asking={sideShowsTopCard ? undefined : agent}
									sideOpen={Boolean(side?.open)}
									onOpenTerminal={terminalShown ? null : answerInTerminal}
									reviewAction={review.action}
									fileContext={fileContext}
								/>
							) : (
								<WorkConversationWait profile={row.direct.source.profile} onAgain={readAgain} />
							)}
						</TeamAttachmentPreviewProvider>
					</ChatFileLinks>
				) : row.agent && (
					<WorkWriteFirst
						profile={row.agent.profile}
						agentId={row.agent.app.id}
						reviewAction={<><WorkReviewAsks agent={row.agent.app} title={name} />{review.action}</>}
						name={name}
						now={now}
						writeInTerminal={writeInTerminal}
						onTerminalSent={terminalShown ? undefined : () => requestInSide({ kind: "terminal", quiet: true })}
						fileContext={fileContext}
					/>
				)}
			</section>
			{agent && side?.open && (
				<AgentLoadInMainConversation value={!!row.direct}>
				<WorkSide
					key={row.key}
					rowKey={row.key}
					agent={agent}
					conversation={activeConversation}
					personalTerminalTarget={shell.target}
					tab={side.tab}
					previewFile={previewFile}
					review={review.panel}
					attentionRequest={attentionRequest}
					showDialog={showDialog}
					onSelectTab={(tab) => {
						// Back on the Work tab, what was asked for is not asked again.
						beforeTerminal.current = undefined;
						setAttentionRequest((asked) => asked && { ...asked, quiet: true });
						openSideTab(row.key, tab);
					}}
					onShowConversation={() => {
						beforeTerminal.current = undefined;
						setAttentionRequest(undefined);
					}}
					onTerminalShown={setTerminalShown}
					onOpenShell={shell.target && shell.open}
					onOpenFilePreview={(target) => openFilePreview(row.key, target)}
					onClearFilePreview={() => clearFilePreview(row.key)}
					onClose={closeSideAndFocusTrigger}
				/>
				</AgentLoadInMainConversation>
			)}
		</WorkConversationArea>
	);
}

/** Whether the agent has a terminal of its own; a Chat agent has none. */
const runsInTerminal = (agent: Agent) => agentSessionWindowTarget(agent)?.kind === "terminal";

/** An agent whose native conversation shows directly in Work before it has
 * written to the person: its head, its editable session, and the right side
 * when asked (About or Team). Its terminal shows in the session's place, not
 * beside it: the column may show it already, and one terminal is never drawn
 * twice here. */
function AgentWork({ row, agent, name, startMessage }: {
	row: WorkRow;
	agent: Agent;
	name: string;
	startMessage?: () => void;
}) {
	const side = useWorkSideStore((state) => state.byRow.get(row.key));
	const review = useWorkReview(row, undefined, !!side?.open && side.tab === "review");
	const openSideTab = useWorkSideStore((state) => state.openTab);
	const closeSide = useWorkSideStore((state) => state.close);
	const shell = useWorkPersonalShell(row);
	const { observed, state } = useNativeAgentResponseState(agent);
	const ended = observed && state === "exited";
	const terminalOpen = useWorkSideStore((state) => state.columnTerminals.has(row.key));
	const setColumnTerminal = useWorkSideStore((state) => state.setColumnTerminal);
	const [focusToken, setFocusToken] = useState(0);
	const [readable, setReadable] = useState<boolean>();
	// A session resumed here starts on its conversation again.
	useEffect(() => {
		if (ended) setColumnTerminal(row.key, undefined);
	}, [ended, row.key, setColumnTerminal]);
	const sectionRef = useRef<HTMLElement>(null);
	useLayoutEffect(() => {
		const section = sectionRef.current;
		return () => {
			if (!useWorkSideStore.getState().columnTerminals.has(row.key)) return;
			const terminal = section?.querySelector('[data-slot="work-terminal"]');
			if (!terminal?.contains(document.activeElement)) return;
			setColumnTerminal(row.key, true);
			// Only what replaces the column at once takes the keyboard over; a
			// column left and shown again later doesn't.
			queueMicrotask(() => {
				const { columnTerminals } = useWorkSideStore.getState();
				if (columnTerminals.has(row.key)) setColumnTerminal(row.key, false);
			});
		};
	}, [row.key, setColumnTerminal]);
	const showOwnTerminal = useCallback(() => {
		setColumnTerminal(row.key, false);
		setFocusToken((token) => token + 1);
	}, [row.key, setColumnTerminal]);
	useWorkAnswerAsked(row.key, ended ? undefined : agent, showOwnTerminal);
	const showTerminal = runsInTerminal(agent) && !ended ? showOwnTerminal : undefined;
	// With nothing to read yet, the terminal is what the column shows anyway.
	const showConversation =
		showTerminal && terminalOpen && readable
			? () => setColumnTerminal(row.key, undefined)
			: undefined;
	const headRef = useRef<HTMLElement>(null);
	const agentIds = useMemo(() => [agent.id], [agent.id]);
	const target = useAgentRevealTargets(agentIds).get(agent.id);
	const pane = target?.kind === "pane" ? target : undefined;
	const paneOwnerId = pane ? `${pane.desktopId}:${pane.panelId}` : undefined;
	const openLargeWindow = agentSessionWindowTarget(agent)
		? () => void openAgentSessionWindow(agent.id, name, paneOwnerId)
		: undefined;
	return (
		<WorkConversationArea rowKey={row.key} sideOpen={!!side?.open}>
			<WorkConversationFollow key={agent.id} agent={agent} />
			<section
				ref={sectionRef}
				data-work-agent={agent.id}
				className="flex min-h-0 min-w-0 flex-1 flex-col"
			>
				<WorkConversationHead
					row={row}
					name={name}
					headRef={headRef}
					onOpenAbout={() => openSideTab(row.key, "about")}
					onOpenTeam={() => openSideTab(row.key, "team")}
					onOpenTerminal={showTerminal}
					onShowConversation={showConversation}
					onStartMessage={startMessage}
					onOpenShell={shell.open}
				/>
				<WorkBackgroundWork agent={agent} />
				<WorkConversation
					agent={agent}
					firstMessage={row.agent && {
						profile: row.agent.profile, name,
						reviewAction: <><WorkReviewAsks agent={agent} title={name} />{review.action}</>,
					}}
					paneId={pane?.panelId}
					onOpenLargeWindow={openLargeWindow}
					forceTerminal={terminalOpen}
					onShowTerminal={showTerminal}
					focusTerminalToken={focusToken || undefined}
					onTranscriptReadable={setReadable}
				/>
			</section>
			{side?.open && (
				<WorkSide
					key={row.key}
					rowKey={row.key}
					agent={agent}
					personalTerminalTarget={shell.target}
					hasWork={false}
					review={review.panel}
					hasFiles={false}
					onOpenShell={shell.target && shell.open}
					tab={side.tab}
					onSelectTab={(tab) => openSideTab(row.key, tab)}
					onClose={() => closeSide(row.key)}
				/>
			)}
		</WorkConversationArea>
	);
}

/** One line: who, in which project, how many of its team work, and the way
 * to its work. With others open beside it, the way to its work is its icon
 * alone, and it closes. */
function WorkConversationHead({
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
	headRef: RefObject<HTMLElement | null>;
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
	return <>{header}<WorkScheduleNotice agent={agent} name={name} /></>;
}

/** Reads the workspace of the conversation shown from the start again, when
 * the person asks to try again. */
const ReadAgain = createContext<() => void>(() => {});

/** The team view's source over the workspace of the backend `profile`, as
 * the list reached it: what the timeline and the box under it read and
 * change. One for each backend, kept while its conversations are picked. */
export function WorkConversationSource({ profile, children }: { profile?: string; children: ReactNode }) {
	const list = directConversations();
	// The workspace is known once the list reached that backend.
	const { rows, sources } = useSyncExternalStore(list.subscribe, list.getState);
	const parties = useMemo(() => rows.flatMap((row) => (row.source.profile === profile ? row.with : [])), [rows, profile]);
	const server = sources.find((each) => each.profile === profile)?.server;
	const there = profile === undefined ? undefined : list.workspaceOf(profile);
	const [tries, again] = useReducer((tried: number) => tried + 1, 0);
	return (
		<ReadAgain.Provider value={again}>
			{there && profile !== undefined ? (
		<ClientSource
			// Another one reads from the start.
			key={tries}
			client={there.client}
			organization={there.organization}
			profile={profile}
			parties={parties}
			files={there.files}
			answers={there.answers === true}
			{...(server === undefined ? {} : { server })}
			decisions={there.decisions}
			secrets={there.secrets}
			keepsSecrets={there.keepsSecrets}
		>
			{children}
		</ClientSource>
			) : (
				<TeamChannelsProvider source={null}>{children}</TeamChannelsProvider>
			)}
		</ReadAgain.Provider>
	);
}

function ClientSource({
	client,
	organization,
	profile,
	parties,
	files,
	answers,
	server,
	decisions,
	secrets,
	keepsSecrets,
	children,
}: {
	client: TeamClient;
	organization: string;
	profile: string;
	/** Whom that backend's conversations are with, as the list read them. */
	parties: readonly TeamParty[];
	/** Absent while that backend keeps no files. */
	files?: WorkspaceFiles;
	/** That backend keeps which message a message answers. */
	answers: boolean;
	/** What the person calls the server that backend runs on. */
	server?: string;
	/** What the person decided there; absent while that backend keeps none. */
	decisions?: ProjectDecisions;
	/** That backend, this computer's, takes a value for an agent's command
	 * (#2843). */
	secrets?: SecretSupport;
	keepsSecrets?: true;
	children: ReactNode;
}) {
	const agents = useBackendAgents(profile);
	const store = useMemo(() => createTeamClientStore(client), [client]);
	useEffect(() => {
		void store.start();
		return () => store.stop();
	}, [store]);
	// What the person reads here waits no longer in the list, nor on the rail
	// and the app's icon. Before the conversation under it reads its first
	// mark, in its own effect.
	useLayoutEffect(
		() =>
			store.observeReadMarks(({ conversation, seq }) =>
				directConversations().heardReadMark(profile, conversation, seq),
			),
		[store, profile],
	);
	useLayoutEffect(() => shareReadMarks(store), [store]);
	const subscribe = useCallback((listener: () => void) => store.subscribe(listener), [store]);
	const getState = useCallback(() => store.getState(), [store]);
	const state = useSyncExternalStore(subscribe, getState);
	const actions = useMemo(
		() => ({
			...directConversationActions(store, client, files),
			...(secrets ? { secrets: createSecretActions(secretCalls, secrets, keepsSecrets && { list: keptFor, give: giveKept }) } : {}),
		}),
		[store, client, files, secrets, keepsSecrets],
	);
	const read = useMemo(() => channelsSnapshot(state, organization, files !== undefined), [state, organization, files]);
	// The same snapshot while the people hold every party by its name in the
	// list: the list changes more often than who is in or what they are called.
	const named = useMemo(() => withParties(read, parties), [read, parties]);
	const snapshot = useMemo(
		() => withBackend(withAppAgents(named, agents), { answers, ...(server === undefined ? {} : { server }) }),
		[named, agents, answers, server],
	);
	const source = useMemo(() => ({ snapshot, actions }), [snapshot, actions]);
	return (
		<TeamChannelsProvider source={source}>
			<TeamDecisionsProvider decisions={decisions}>{children}</TeamDecisionsProvider>
		</TeamChannelsProvider>
	);
}

/** The conversation once its workspace listed it. */
function useListedConversation(conversation?: string) {
	const source = useOptionalTeamChannels();
	const readAgain = useContext(ReadAgain);
	// Its backend was not reached yet: there is no workspace to read.
	if (!source || conversation === undefined) return {};
	const { snapshot } = source;
	const organization = snapshot.organizations[0]?.id;
	if (organization === undefined) return { readAgain };
	const key = conversationKey(organization, conversation);
	const listed = snapshot.conversations.get(organization)?.find((each) => each.key === key);
	return { listed, readAgain, ready: snapshot.messages.has(key) };
}

function DirectTimeline({
	row,
	profile,
	listed,
	name,
	asking,
	sideOpen,
	onOpenTerminal,
	reviewAction,
	fileContext,
}: {
	row: WorkRow;
	profile: string;
	listed: TeamListedConversation;
	name: string;
	asking?: Agent;
	sideOpen: boolean;
	onOpenTerminal?: (() => void) | null;
	reviewAction?: ReactNode;
	fileContext?: NativeSearchFileContext;
}) {
	const { snapshot, actions } = useTeamChannels();
	const readAgain = useContext(ReadAgain);
	const { fontSize, lineHeight } = useChatContentTypography();
	const { key } = listed;
	const recipient = row.direct && partyAgentId(row.direct);
	const liveRecipient = row.direct && liveDirectAgentId(row.direct);
	const offer = actions.secrets?.offer;
	const compose = useWorkConversationStore((state) => state.compose);
	const place = conversationOf(key);
	const focusRequested = typeof compose === "string" ? compose === row.key
		: compose?.organization === place.organization && compose.conversation === place.conversation;
	const focusHandled = useCallback(() => {
		if (compose) useWorkConversationStore.getState().composerFocused(compose);
	}, [compose]);
	const started = useWorkNewStore((state) => state.started);
	const [latest, setLatest] = useState(true);
	const told = useTellChatView({ ...conversationOf(key), latest });
	const readMark = useReadingMark(listed, told);
	useEffect(() => actions.show(key), [actions, key]);
	const read = snapshot.messages.get(key);
	const failedStart = useFailedStart(row);
	const messages = useMemo(
		() => (failedStart && read ? undelivered(read, snapshot.viewer, failedStart) : read),
		[read, failedStart, snapshot.viewer],
	);
	const startedIt = started?.profile === profile && started.conversation === conversationOf(key).conversation;
	const startedHere =
		startedIt &&
		!(messages ?? []).some((message) =>
			message.seq > started.seq && (!(started.providerNotice || started.accountNotice || started.placeNotice) || message.author === snapshot.viewer),
		);
	const reset = startedHere ? startNoteReset(started) : undefined;
	const expired = useClockValue((now) => reset !== undefined && now >= reset, reset !== undefined);
	const notice = startedHere && startNote(
		started, (messages ?? []).some((message) => message.seq > started.seq), expired,
	);
	const waiting = hasDeliveryWait(messages ?? []) || hasUnansweredReceipt(messages ?? []);
	useEffect(() => {
		if (!waiting || !actions.refreshMessages) return;
		return followDeliveryWait(() => actions.refreshMessages!(key), () => document.visibilityState !== "hidden");
	}, [actions, key, waiting]);
	const milestones = snapshot.milestones.get(key);
	const missing = snapshot.missing?.get(key)?.find((each) => each.thread === undefined)?.seq;
	const rows = useMemo(
		() =>
			timelineRows(
				messages ?? [],
				milestones ?? [],
				{ kind: "conversation", lastReadSeq: readMark, viewer: snapshot.viewer },
				missing,
			),
		[messages, milestones, readMark, snapshot.viewer, missing],
	);
	const granted = useMemo(() => grantedBetweenTwo(listed.granted), [listed.granted]);
	const steps = useWorkAgentStepsRow(listed);
	// No thread between two: one message is replied to in the box (#2651).
	const noThread = useCallback(() => {}, []);
	// A file dropped anywhere on the conversation goes to its box.
	return (
		<FileDropArea className="@container/chat flex min-h-0 min-w-0 flex-1 flex-col" style={{ fontSize, lineHeight }}>
			{rows.length === 0 ? (
				// Not read yet is not empty: only one that was read says so.
				messages === undefined ? (
					<WorkConversationWait profile={profile} onAgain={readAgain} />
				) : (
					<WorkConversationEmpty profile={profile} />
				)
			) : (
				<TeamTimeline
					conversation={key}
					rows={rows}
					granted={granted}
					inThread={false}
					onOpenThread={noThread}
					onLatestShown={setLatest}
					rowsAtEnd
					messageLineHeight={Math.max(lineHeight, 1.65)}
					// Adjacent rows already contribute 2px each to the 12px gap.
					groupedMessagePadding={8}
					extra={steps}
				/>
			)}
			<KeptClear className="flex flex-col">
				{/* Requests and failures stand below the list, with the composer. */}
				<WorkAgentAsks
					agent={asking} title={name} onOpenTerminal={onOpenTerminal}
					unlisted={!row.agent?.app && liveRecipient ? { profile, agentId: liveRecipient } : undefined}
					line={<WorkFailedStart row={row} name={name} line={<TeamAgentNow listed={listed} sideOpen={sideOpen} profile={profile} departed={!liveRecipient} />} />}
				/>
				{startedHere && (
					<WorkStartedBanner
						started={started}
						name={name}
						agent={row.agent?.app}
						notice={notice || undefined}
					/>
				)}
				{startedIt && offerStands(started, messages, snapshot.viewer) && <WorkCloudOffer key={started.requestId} started={started} />}
				{/* Only a conversation already read has a box. What was read
				    stays while its backend is away, and says so over the box. */}
				{messages !== undefined && (
					<>
						<WorkConversationAway profile={profile} onAgain={readAgain} />
						{reviewAction}
						{!failedStart && row.agent && (
							<div className="px-2 @2xl/chat:px-3">
								<WorkAgentLoad key={row.key} profile={profile} agent={row.agent.app} />
							</div>
						)}
						{/* Its start ended with the person's answer: no message reaches it. */}
						{!failedStart?.folderDeclined && (
							<>
								<WorkFirstDraftLeftover profile={profile} agentId={recipient} name={name} fileContext={fileContext} />
								<TeamComposer
									key={String(key)}
									conversation={key}
									granted={granted}
									extraControl={offer && recipient && (
										<WorkGiveSecret
											key={recipient}
											prepare={() => offer(key, recipient)}
											kept={actions.secrets?.kept && (async () => actions.secrets?.kept?.(key, { agentId: recipient }))}
											refresh={() => void actions.refreshMessages?.(key)}
										/>
									)}
									placeholder={name ? t("team.composer.placeholder", { name }) : t("team.composer.placeholderUnnamed")}
									focusRequested={focusRequested}
									onFocusRequestHandled={focusHandled}
									fileContext={fileContext}
								/>
							</>
						)}
					</>
				)}
			</KeptClear>
		</FileDropArea>
	);
}
