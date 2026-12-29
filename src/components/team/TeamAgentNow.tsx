// The one line under a direct conversation's last message that says what its
// agent is doing now (#2967), in its mark's own words: that it works, for
// how long and what its program reports, where they are known; that its
// Host has had no sign of it for long; the wait; that its session ended; or
// that this window can't reach it.
import { ChevronRight } from "lucide-react";
import { createContext, type ReactNode, useContext } from "react";
import { ChatTurnFailureActions, TurnFailureDetailLine, UnconfirmedTurnAdvice } from "@/components/agents/chat/ChatTurnFailureActions";
import { FailedTurnBox } from "@/components/agents/chat/FailedTurnBox";
import { Button } from "@/components/ui/button";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { AgentContinuesLine } from "@/components/team/AgentContinuesLine";
import { NowLine } from "@/components/team/NowLine";
import { WaitBar } from "@/components/team/WaitBar";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import {
	stopWords,
	useAgentNow,
	useProfiledAgent,
	useQuietProgressNowMs,
	useVerifiedAgentActivityAt,
	useRestingText,
	useWorkedFor,
} from "@/components/team/useAgentNow";
import { useWorkAgentSignIn } from "@/components/work/useWorkAgentSignIn";
import { useWorkNeedsSignIn } from "@/components/work/useWorkNeedsSignIn";
import { useWorkResume } from "@/components/work/useWorkResume";
import { WorkUnfinishedBar } from "@/components/work/WorkUnfinishedBar";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { hasUnstaffedWork, useAgentUnfinishedItem, useLeadProgress } from "@/lib/agents/agentUnfinishedStore";
import { exitedOnItsOwn } from "@/lib/agents/needsPerson";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import type { TurnFailurePresentation } from "@/lib/agents/chat/turnFailureReason";
import {
	type AgentDisplayState,
	isFailedDisplayState,
} from "@/lib/agents/agentStateModel";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { resolveText, t } from "@/lib/i18n";
import { CHAT_QUIET_ACTION, CHAT_QUIET_LABEL } from "@/lib/ui/chatQuietAction";
import { dmPartner, type TeamListedConversation } from "@/lib/team/teamModel";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import { cn } from "@/lib/utils";
import { type AgentStop, unansweredSinceMs } from "@/lib/work/agentNow";
import { agentNowAllowsUnfinished } from "@/lib/work/unfinishedNotice";
import { formatHeavyTurnWait } from "@/lib/work/heavyTurnWait";
import { quietProgressDetail, unansweredStretchSinceMs } from "@/lib/work/quietProgress";
import { isWorkAttentionState } from "@/lib/work/workSideWorkView";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import type { Agent } from "@/types";

const OpenAgentWork = createContext<
	((display: AgentDisplayState) => void) | undefined
>(undefined);

/** Opens where the agent's attention mark (approval, input, sign-in) can be
 * answered, where the screen has an answerable surface. */
export const OpenAgentWorkProvider = OpenAgentWork.Provider;

/** Shows the terminal of the agent the conversation is with, where the
 * screen can and the agent has one. */
export const OpenAgentTerminal = createContext<(() => void) | undefined>(undefined);
export const OpenAgentTerminalProvider = OpenAgentTerminal.Provider;

function Quote({ message }: { message: string | undefined }) {
	return message ? (
		<span className="min-w-0 truncate text-muted-foreground">
			{t("agents.row.programQuote", { message })}
		</span>
	) : null;
}

const Dot = () => (
	<span aria-hidden="true" className="shrink-0">
		·
	</span>
);

/** Over the box: the agent's last turn failed. It says why and offers what the
 * agent's Chat pane does, where the reason is known (`failure`), when it
 * stopped (`stop`), and always the way to its work, where the screen has
 * one (#4284). */
export function FailedTurnBar({
	failure,
	stop = {},
	reported,
	atLimit,
	clientMessageId,
	children,
}: {
	failure?: TurnFailurePresentation;
	stop?: AgentStop;
	reported?: string;
	/** The turn stopped at a usage or rate limit, even without a loaded `failure`. */
	atLimit?: boolean;
	/** The message that began the failed turn. */
	clientMessageId?: string | null;
	/** What came of the last way on, under the reason. */
	children?: ReactNode;
}) {
	const openWork = useContext(OpenAgentWork);
	const terminal = useContext(OpenAgentTerminal);
	const { text, atMs, atLimit: fromStop, recoveries } = failure
		? { text: t(failure.copy, failure.vars), atMs: stop.sinceMs, atLimit: failure.atLimit, recoveries: failure.recoveries }
		: stopWords(stop, undefined, atLimit);
	const detail = failure?.detail && resolveText(failure.detail);
	// The sentence of a fault that may pass says it all; the provider's code
	// for it is there on hover.
	const coded = detail && recoveries.includes("retry") ? detail : undefined;
	return (
		<FailedTurnBox slot="team-agent-now" text={text} title={coded} atMs={atMs} atLimit={atLimit || fromStop} unconfirmed={failure?.unconfirmed}>
			<Quote message={reported} />
			{failure && !coded && <TurnFailureDetailLine failure={failure} className="text-muted-foreground" />}
			<UnconfirmedTurnAdvice failure={failure} clientMessageId={clientMessageId} />
			{children}
			<ChatTurnFailureActions failure={{ recoveries }} clientMessageId={clientMessageId}>
				{openWork && (
					<Button
						type="button"
						size="xs"
						variant="outline"
						wrap
						className={CHAT_QUIET_ACTION}
						onClick={() => openWork("error")}
					>
						{t(terminal ? "agents.nativeChat.answer.openTerminal" : "work.conversation.showWork")}
					</Button>
				)}
			</ChatTurnFailureActions>
		</FailedTurnBox>
	);
}

/** Also shown when a program asks its first question before the first message. */
export function AgentWaitBar({ display, reported, stop, onAct }: {
	display: AgentDisplayState;
	reported?: string;
	stop?: AgentStop;
	/** Answers it itself, instead of opening the agent's work. */
	onAct?: () => void;
}) {
	const openWork = useContext(OpenAgentWork);
	if (isFailedDisplayState(display)) {
		return <FailedTurnBar reported={reported} stop={stop} atLimit={display === "limit"} />;
	}
	const run = onAct ?? (openWork && isWorkAttentionState(display) ? () => openWork(display) : undefined);
	const act = t(display === "signedOut" ? "agents.row.signInExit" : "work.conversation.showWork");
	return (
		<WaitBar
			slot="team-agent-now"
			action={run && { label: act, run }}
		>
			<span className="flex min-w-0 flex-1 items-baseline gap-1.5">
				<span className="shrink-0 font-medium text-foreground">
					{t(AGENT_STATUS_MARK[display].labelKey)}
				</span>
				<Quote message={reported} />
			</span>
			{run && (
				<span
					aria-hidden="true"
					className="ml-auto inline-flex shrink-0 items-center gap-0.5 text-meta font-medium text-muted-foreground transition-colors group-hover/agent-wait:text-foreground"
				>
					{act}
					<ChevronRight className="size-3.5" />
				</span>
			)}
		</WaitBar>
	);
}

/** A signed-out agent's line. A Chat has no terminal to sign in at, so its
 * line opens the sign-in itself. */
function SignedOutBar({ agent }: { agent: Agent }) {
	const signIn = useWorkAgentSignIn(agent);
	return (
		<AgentWaitBar
			display="signedOut"
			onAct={signIn && agentSessionWindowTarget(agent)?.kind === "chat" ? () => void signIn.open() : undefined}
		/>
	);
}

/** An ended agent's line while its login needs a sign-in: that comes first,
 * and the Resume stays beside it unless it would stop there again. When no
 * sign-in is required and the backend reports unfinished work, render the
 * quiet unfinished bar in place of the plain "Not running" line (#4859). */
function EndedLine({
	agent,
	state,
	resume,
	unfinished,
}: {
	agent: Agent;
	state: ReactNode;
	resume: (second?: boolean) => ReactNode;
	unfinished?: ReactNode;
}) {
	const needed = useWorkNeedsSignIn(agent);
	const signIn = useWorkAgentSignIn(agent);
	if (!needed.signIn) {
		if (unfinished) return <>{unfinished}</>;
		return (
			<NowLine>
				{state}
				{resume()}
			</NowLine>
		);
	}
	return (
		<NowLine>
			<span className="shrink-0">
				{t(needed.signedOut ? "agents.status.signedOut" : "agents.row.stoppedAtSignIn")}
			</span>
			<Button
				type="button"
				size="xs"
				variant="attention"
				className="shrink-0"
				onClick={() => void (signIn ? signIn.open() : revealAgent(agent.id))}
			>
				{t("agents.row.signInExit")}
			</Button>
			{!needed.signedOut && resume(true)}
		</NowLine>
	);
}

export function TeamAgentNow({
	listed,
	sideOpen = false,
	profile,
	departed = false,
}: {
	listed: TeamListedConversation;
	/** When true, the side pane already shows live work so the conversation
	 * keeps its compact status line instead of duplicating interim findings. */
	sideOpen?: boolean;
	/** The backend that hosts this conversation, for unlisted Chat agents. */
	profile?: string;
	/** True when the partner has departed its backend (`here === false`). */
	departed?: boolean;
}) {
	const { snapshot } = useTeamChannels();
	const partner = dmPartner(snapshot, listed.conversation);
	const messages = snapshot.messages.get(listed.key);
	const stretchSinceMs = unansweredStretchSinceMs(messages, snapshot.viewer);
	const now = useAgentNow(
		partner,
		stretchSinceMs ?? unansweredSinceMs(messages, snapshot.viewer),
		profile,
		departed,
	);
	// A move to another account began after the message its work counts from.
	const worked = useWorkedFor(
		now?.kind === "responding" && !now.switchingAccount ? now.compactingSinceMs ?? now.sinceMs : undefined,
	);
	const heavyTurnWorked = useWorkedFor(
		now?.kind === "responding" ? now.heavyTurnWait?.sinceMs : undefined,
	);
	const resting = useRestingText(now?.kind === "away" ? now.restingSinceMs : undefined);
	const progress = snapshot.progress?.get(listed.key);
	const liveActivityAtMs = useVerifiedAgentActivityAt(partner, profile);
	const nowMs = useQuietProgressNowMs(
		!sideOpen && now?.kind === "responding" && stretchSinceMs !== undefined,
	);
	const quiet = now?.kind === "responding" && now.compactingSinceMs !== undefined ? undefined : quietProgressDetail({
		now,
		sideOpen,
		progress,
		stretchSinceMs,
		liveActivityAtMs,
		nowMs,
	});
	// One of this app's agents whose session ended: Resume, right above the
	// box (#3407). Narrowed by backend profile so a namesake on another backend
	// never supplies controls or exit state for an unlisted agent.
	const partnerAgentId = partner?.kind === "agent" ? partner.agentId : undefined;
	const ended = now?.kind === "away" && now.display === "exited" ? partnerAgentId : undefined;
	const signedOut = now?.kind === "waits" && now.display === "signedOut" ? partnerAgentId : undefined;
	const partnerApp = useProfiledAgent(partnerAgentId, profile);
	const app = ended !== undefined || signedOut !== undefined ? partnerApp : undefined;
	const { resume, resuming } = useWorkResume(app);
	const needs = useNeedsPerson();
	const partnerNeedsSignIn = useWorkNeedsSignIn(partnerApp);
	const partnerDisplayState = useAgentAttention((state) =>
		partnerApp ? state.displayStates[partnerApp.id] : undefined,
	);
	const partnerRestingAfterFailure = useAgentAttention((state) =>
		partnerApp ? Boolean(state.restingAfterFailure[partnerApp.id]) : false,
	);
	const unfinishedProfile = partnerApp
		? agentManagerBackendProfileId(partnerApp)
		: profile;
	const unfinishedEntry = useAgentUnfinishedItem(unfinishedProfile, partnerAgentId);
	const claims = useLeadProgress(unfinishedProfile, partnerAgentId);
	const canShowUnfinished = agentNowAllowsUnfinished(now, {
		departed,
		displayState: partnerApp ? partnerDisplayState : undefined,
		needsSignIn: partnerNeedsSignIn.signIn,
		restingAfterFailure: partnerRestingAfterFailure,
	});
	const unfinishedBar =
		canShowUnfinished && (unfinishedEntry || hasUnstaffedWork(claims)) && unfinishedProfile && partnerAgentId ? (
			<WorkUnfinishedBar profile={unfinishedProfile} agentId={partnerAgentId} />
		) : undefined;
	if (now === undefined) return unfinishedBar ?? null;
	if (signedOut && app) return <SignedOutBar agent={app} />;
	if (now.kind === "waits") return <AgentWaitBar display={now.display} reported={now.reported} stop={now.stop} />;
	if (now.kind === "continues") return <AgentContinuesLine atMs={now.atMs} fault={now.fault} />;
	// An ended session reads as its Work row says it (#3407).
	const crashed =
		partnerAgentId !== undefined &&
		(profile === undefined || partnerApp !== undefined) &&
		exitedOnItsOwn(needs.get(partnerAgentId));
	const away = crashed ? "agents.row.unexpectedExit" : "work.conversations.notRunning";
	const state = now.kind === "away" && (
		<span className="shrink-0">
			{now.restsAfterFailure && !crashed && (
				<>
					<span className={now.restsAfterFailure === "limit" ? "text-status-warn" : "text-status-error"}>
						{t(now.restsAfterFailure === "limit" ? "agents.status.limitReached" : "agents.chat.lifecycle.turn_failed")}
					</span>
					{" · "}
				</>
			)}
			{resting && !crashed
				? resting
				: t(now.display === "exited" ? away : AGENT_STATUS_MARK[now.display].labelKey)}
		</span>
	);
	const resumeButton = (second?: boolean) => {
		const quiet = second || (resting && !crashed);
		return resume && (
			<Button
				type="button"
				size="xs"
				variant={quiet ? "outline" : "attention"}
				className={cn("shrink-0", quiet && CHAT_QUIET_LABEL)}
				disabled={resuming}
				aria-busy={resuming || undefined}
				onClick={resume}
			>
				{t("common.resumeContinue")}
			</Button>
		);
	};
	if (now.kind === "away") {
		if (app) {
			return (
				<EndedLine
					agent={app}
					state={state}
					resume={resumeButton}
					unfinished={unfinishedBar}
				/>
			);
		}
		return unfinishedBar ?? <NowLine>{state}</NowLine>;
	}
	if (now.compactingSinceMs === undefined && now.heavyTurnWait) {
		return (
			<NowLine>
				<span data-slot="work-heavy-turn-wait" className="min-w-0 truncate tabular-nums">
					{formatHeavyTurnWait(now.heavyTurnWait, heavyTurnWorked, {
						one: () => t("work.conversations.heavyTurnWaitOne"),
						other: (count) => t("work.conversations.heavyTurnWaitOther", { count }),
						elapsed: (time) => t("work.conversations.heavyTurnWaitElapsed", { time }),
					})}
				</span>
			</NowLine>
		);
	}
	return (
		// The word moves while the agent is seen to work, and stands still once
		// nothing says it does.
		<NowLine>
			{now.unconfirmed ? (
				<span className="shrink-0" title={t("agents.progress.unconfirmedDescription")}>
					{t("agents.progress.unconfirmed")}
				</span>
			) : (
				<TextShimmer className="shrink-0">
					{now.switchingAccount
						? t("agents.row.switchingAccount")
						: now.compactingSinceMs !== undefined
							? t("common.compactingConversation")
							: t(AGENT_STATUS_MARK[now.display].labelKey)}
				</TextShimmer>
			)}
			{worked && (
				<>
					<Dot />
					<span className="shrink-0 tabular-nums">{worked}</span>
				</>
			)}
			{quiet?.kind === "finding" ? (
				<>
					<Dot />
					<span
						data-slot="work-quiet-progress"
						title={quiet.text}
						className="min-w-0 truncate text-muted-foreground"
					>
						{quiet.text}
					</span>
				</>
			) : quiet?.kind === "step" ? (
				<>
					<Dot />
					<Quote message={quiet.text} />
				</>
			) : quiet?.kind === "activity" ? (
				<>
					<Dot />
					<span
						data-slot="work-quiet-progress"
						className="min-w-0 truncate text-muted-foreground"
					>
						{t("work.backgroundWork.activeAgo", {
							age: formatRelativeAge(quiet.atMs, quiet.nowMs),
						})}
					</span>
				</>
			) : (
				now.reported && (
					<>
						<Dot />
						<Quote message={now.reported} />
					</>
				)
			)}
		</NowLine>
	);
}
