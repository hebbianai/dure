// The one line under a direct conversation's last message that says what its
// agent is doing now (#2967), in its mark's own words: that it works, for
// how long and what its program reports, where they are known; that its
// Host has had no sign of it for long; the wait; that its session ended; or
// that this window can't reach it.
import { ChevronRight } from "lucide-react";
import { createContext, type ReactNode, useContext } from "react";
import { ChatTurnFailureActions, TurnFailureDetailLine } from "@/components/agents/chat/ChatTurnFailureActions";
import { Button } from "@/components/ui/button";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { Titled } from "@/components/ui/tooltip";
import { WaitBar } from "@/components/team/WaitBar";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { agentRecoveryText } from "@/components/agents/AgentRow";
import { useIndexedAgent } from "@/components/agents/useAgentIndex";
import { useNeedsPerson } from "@/components/agents/useNeedsPerson";
import {
	stopWords,
	useAgentNow,
	useQuietProgressNowMs,
	useVerifiedAgentActivityAt,
	useRestingText,
	useWorkedFor,
} from "@/components/team/useAgentNow";
import { useWorkAgentSignIn } from "@/components/work/useWorkAgentSignIn";
import { useWorkNeedsSignIn } from "@/components/work/useWorkNeedsSignIn";
import { useWorkResume } from "@/components/work/useWorkResume";
import { exitedOnItsOwn } from "@/lib/agents/needsPerson";
import { AGENT_STATUS_MARK } from "@/lib/agents/agentStatusMark";
import type { TurnFailurePresentation } from "@/lib/agents/chat/turnFailureReason";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { revealAgent } from "@/lib/agents/nextUpNavigation";
import { resolveText, t } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { dmPartner, type TeamListedConversation } from "@/lib/team/teamModel";
import { formatRelativeAge } from "@/lib/ui/relativeAge";
import { cn } from "@/lib/utils";
import { momentLabel } from "@/lib/ui/moment";
import { type AgentStop, unansweredSinceMs } from "@/lib/work/agentNow";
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

function Quote({ message, emphasis = false }: { message: string | undefined; emphasis?: boolean }) {
	return message ? (
		<span className={cn("min-w-0 truncate", emphasis ? "text-foreground/90" : "text-muted-foreground")}>
			{t("agents.row.programQuote", { message })}
		</span>
	) : null;
}

const LINE = "flex min-w-0 items-baseline gap-2 text-[0.85em] text-muted-foreground";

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
	children,
}: {
	failure?: TurnFailurePresentation;
	stop?: AgentStop;
	reported?: string;
	/** What came of the last way on, under the reason. */
	children?: ReactNode;
}) {
	const openWork = useContext(OpenAgentWork);
	const terminal = useContext(OpenAgentTerminal);
	const { text, atMs, recoveries } = failure
		? { text: t(failure.copy, failure.vars), atMs: stop.sinceMs, recoveries: failure.recoveries }
		: stopWords(stop);
	const detail = failure?.detail && resolveText(failure.detail);
	// The sentence of a fault that may pass says it all; the provider's code
	// for it is there on hover.
	const coded = detail && recoveries.includes("retry") ? detail : undefined;
	return (
		<WaitBar slot="team-agent-now" tone={failure?.atLimit ? "attention" : "danger"} stacked>
			<div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-1.5 [&_button]:text-foreground">
				<Titled title={coded}>
					<span
						role="status"
						className={cn("min-w-0 font-semibold", failure?.atLimit ? "text-status-warn" : "text-status-error")}
					>
						{text}
					</span>
				</Titled>
				{atMs !== undefined && (
					<span className="shrink-0 text-muted-foreground tabular-nums">{momentLabel(atMs, Date.now())}</span>
				)}
				<Quote message={reported} emphasis />
				{failure && !coded && <TurnFailureDetailLine failure={failure} className="text-muted-foreground" />}
				{children}
				<ChatTurnFailureActions failure={{ recoveries }}>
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
			</div>
		</WaitBar>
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
	if (display === "error") return <FailedTurnBar reported={reported} stop={stop} />;
	const run = onAct ?? (openWork && isWorkAttentionState(display) ? () => openWork(display) : undefined);
	const act = t(display === "signedOut" ? "agents.row.signInExit" : "work.conversation.showWork");
	return (
		<WaitBar
			slot="team-agent-now"
			action={run && { label: act, run }}
		>
			<span className="flex min-w-0 flex-1 items-baseline gap-1.5">
				<span className="shrink-0 font-semibold text-status-warn">
					{t(AGENT_STATUS_MARK[display].labelKey)}
				</span>
				<Quote message={reported} emphasis />
			</span>
			{run && (
				<span
					aria-hidden="true"
					className="ml-auto inline-flex shrink-0 items-center gap-0.5 rounded-md border border-status-warn/40 bg-status-warn/15 px-2 py-0.5 text-[11px] font-medium text-status-warn transition-colors group-hover/agent-wait:bg-status-warn/25"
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
 * and the Resume stays beside it unless it would stop there again. */
function EndedLine({ agent, state, resume }: { agent: Agent; state: ReactNode; resume: (second?: boolean) => ReactNode }) {
	const needed = useWorkNeedsSignIn(agent);
	const signIn = useWorkAgentSignIn(agent);
	if (!needed.signIn)
		return (
			<>
				{state}
				{resume()}
			</>
		);
	return (
		<>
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
		</>
	);
}

/** That the agent goes on by itself, and when: no one needs to act (#4550). */
export function AgentContinuesLine({ atMs }: { atMs: number }) {
	return <NowLine>{agentRecoveryText({ continuesAtMs: atMs })}</NowLine>;
}

/** The line's place, level with the words of the message above it. */
function NowLine({ children }: { children: ReactNode }) {
	return (
		// No live region: its time changes as the turn goes.
		<div data-slot="team-agent-now" className="shrink-0 px-2.5 pb-1 @2xl/chat:px-4">
			<div className="grid grid-cols-[1.5rem_minmax(0,1fr)] gap-x-2.5">
				<div className="col-start-2 min-w-0">
					<div className={LINE}>{children}</div>
				</div>
			</div>
		</div>
	);
}

export function TeamAgentNow({
	listed,
	sideOpen = false,
}: {
	listed: TeamListedConversation;
	/** When true, the side pane already shows live work so the conversation
	 * keeps its compact status line instead of duplicating interim findings. */
	sideOpen?: boolean;
}) {
	const { snapshot } = useTeamChannels();
	const partner = dmPartner(snapshot, listed.conversation);
	const messages = snapshot.messages.get(listed.key);
	const stretchSinceMs = unansweredStretchSinceMs(messages, snapshot.viewer);
	const now = useAgentNow(partner, stretchSinceMs ?? unansweredSinceMs(messages, snapshot.viewer));
	// A move to another account began after the message its work counts from.
	const worked = useWorkedFor(
		now?.kind === "responding" && !now.switchingAccount ? now.compactingSinceMs ?? now.sinceMs : undefined,
	);
	const resting = useRestingText(now?.kind === "away" ? now.restingSinceMs : undefined);
	const progress = snapshot.progress?.get(listed.key);
	const liveActivityAtMs = useVerifiedAgentActivityAt(partner);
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
	// box (#3407).
	const ended = now?.kind === "away" && now.display === "exited" && partner?.kind === "agent" ? partner.agentId : undefined;
	const signedOut = now?.kind === "waits" && now.display === "signedOut" && partner?.kind === "agent" ? partner.agentId : undefined;
	const app = useIndexedAgent(ended ?? signedOut ?? "");
	const { resume, resuming } = useWorkResume(app);
	const needs = useNeedsPerson();
	if (now === undefined) return null;
	if (signedOut && app) return <SignedOutBar agent={app} />;
	if (now.kind === "waits") return <AgentWaitBar display={now.display} reported={now.reported} stop={now.stop} />;
	if (now.kind === "continues") return <AgentContinuesLine atMs={now.atMs} />;
	// An ended session reads as its Work row says it (#3407).
	const crashed = partner?.kind === "agent" && exitedOnItsOwn(needs.get(partner.agentId ?? ""));
	const away = crashed ? "agents.row.unexpectedExit" : "work.conversations.notRunning";
	const state = now.kind === "away" && (
		<span className="shrink-0">
			{now.restsAfterFailure && !crashed && (
				<>
					<span className="text-status-error">{t("agents.chat.lifecycle.turn_failed")}</span>
					{" · "}
				</>
			)}
			{resting && !crashed
				? resting
				: t(now.display === "exited" ? away : AGENT_STATUS_MARK[now.display].labelKey)}
		</span>
	);
	const resumeButton = (second?: boolean) => resume && (
		<Button
			type="button"
			size="xs"
			variant={second || (resting && !crashed) ? "outline" : "attention"}
			className="shrink-0"
			disabled={resuming}
			aria-busy={resuming || undefined}
			onClick={resume}
		>
			{t("common.resumeContinue")}
		</Button>
	);
	if (now.kind === "away")
		return <NowLine>{app ? <EndedLine agent={app} state={state} resume={resumeButton} /> : state}</NowLine>;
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
