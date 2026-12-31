// What the agent of a direct conversation asks its person, at the bottom of
// the conversation (#3085): the card its Chat shows, answered the same way,
// in place of the line that names the wait. Once the request is answered or
// ends, anywhere, its card goes on every surface, as in Chat. With no
// request, or one its backend does not say, the line of what the agent does
// now stays (TeamAgentNow).
import { type ReactNode, useMemo } from "react";
import { useShallow } from "zustand/react/shallow";
import { WorkAppWrite, WorkAppWriteHistory } from "@/components/work/WorkAppWrite";
import { appWriteFor, appWriteOn } from "@/lib/agents/appWrites";
import { WorkWaitingReview } from "@/components/work/WorkWaitingReview";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { AgentChatPendingAnswer } from "@/components/agents/chat/AgentChatPendingAnswer";
import { ChatProviderExitNotice } from "@/components/agents/chat/ChatProviderExitNotice";
import {
	type ChatGoOn,
	type ChatTurnFailureRecovery,
	ChatTurnFailureSurfaceProvider,
	limitedTurnFailure,
} from "@/components/agents/chat/ChatTurnFailureActions";
import { useGoOn } from "@/components/agents/chat/useGoOn";
import { useAgentChatSession } from "@/components/agents/chat/useAgentChatSession";
import {
	NativeAgentRequestCards,
	useNativeAgentRequests,
} from "@/components/agents/NativeAgentRequestCards";
import {
	useAgentDisplayState,
	useNativeAgentResponseState,
} from "@/components/agents/useAgentDisplayState";
import { useRuntimeOwnedValue } from "@/components/agents/useRuntimeOwnedValue";
import { FailedTurnBar } from "@/components/team/TeamAgentNow";
import { useAppAgentNow, useUnlistedChatActivity } from "@/components/team/useAgentNow";
import { signsInOnItsHost } from "@/components/work/WorkAccount";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import { useWorkChatComposerInputs } from "@/components/work/useWorkChatComposerInputs";
import { useWorkFailedTurnSwitch } from "@/components/work/useWorkFailedTurnSwitch";
import { useWorkGoOnWithModel } from "@/components/work/useWorkGoOnWithModel";
import { useWorkTurnRecovery } from "@/components/work/useWorkTurnRecovery";
import { useTerminalGoOn, WorkStoppedAgent } from "@/components/work/WorkStoppedAgent";
import { t } from "@/lib/i18n";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import {
	type AgentDisplayState,
	isFailedDisplayState,
} from "@/lib/agents/agentStateModel";
import { presentActionError } from "@/lib/agents/chat/actionErrorPresentation";
import { currentProviderExit } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { canResendFailedTurn, failedTurnHeldDeleted, unconfirmedToSendAgain } from "@/lib/agents/chat/failedTurnResend";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import type { NativeAgentRequestAnswer } from "@/lib/agents/chat/nativeAgentPendingRequest";
import { type LatestTurnFailure, latestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import {
	presentTurnFailure,
	stoppedAtLimit,
	type TurnFailurePresentation,
} from "@/lib/agents/chat/turnFailureReason";
import { presentedModel } from "@/lib/agents/agentLaunchSelectionSurface";
import { goesOnElsewhere } from "@/lib/agents/providerMove";
import {
	structuredActivityDisplayState,
	unlistedChatProfile,
} from "@/lib/agents/structuredAgentRuntime";
import { matchedLimitReached, terminalTurnFailure } from "@/lib/agents/terminalTurnFailure";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";
import type { Agent } from "@/types";

export function WorkAgentAsks({
	agent,
	unlisted,
	title,
	line,
	onOpenTerminal,
}: {
	/** The app's agent the conversation is with, while the card is the
	 * conversation's to show; absent for one the app doesn't run, and while
	 * its work beside shows the card, which keeps the line. */
	agent?: Agent;
	/** A Work conversation whose agent isn't in the app's own list yet: its
	 * backend's chat activity feed still names its session and open requests. */
	unlisted?: { readonly profile: string; readonly agentId: string };
	/** What the conversation calls the agent, for its terminal's window. */
	title?: string;
	/** The line of what the agent does now. */
	line: ReactNode;
	/** Opens this agent's terminal view in place when a request can only be
	 * answered in the terminal; falls back to the agent's large window. Null
	 * while that terminal shows already: the card offers no way there. */
	onOpenTerminal?: (() => void) | null;
}) {
	if (!agent) return unlisted ? (
		<>
			<UnlistedChatAgentAsks
				profile={unlisted.profile}
				agentId={unlisted.agentId}
				line={line}
			/>
			<ServerAppAsks {...unlisted} />
		</>
	) : line;
	const target = agentSessionWindowTarget(agent);
	const own = !target ? line : target.kind === "chat" ? (
		<ChatAgentAsks agent={agent} profile={target.profile} line={line} />
	) : (
		<TerminalAgentAsks
			agent={agent}
			title={title}
			line={line}
			onOpenTerminal={onOpenTerminal}
		/>
	);
	return <>{own}<WorkReviewAsks agent={agent} title={title} /></>;
}

/** A terminal on a server can have a direct conversation before this
 * computer has a local record for it. The card still names its exact origin. */
export function ServerAppAsks({ profile, agentId }: { profile: string; agentId: string }) {
	const actions = useAgentAttention(useShallow(({ appWrites }) =>
		appWrites.filter(request => appWriteOn(profile, request) && request.agentId === agentId),
	));
	if (!actions.length) return null;
	const stack = actions.map(({ id, status }) => [id, status].join(":"));
	return <AsksPlace>
		<div className="flex max-h-[65vh] flex-col gap-2 overflow-y-auto">
			{actions.map(request => (
				<WorkAppWrite key={request.id} request={request} agentName={agentId} stack={stack} />
			))}
		</div>
	</AsksPlace>;
}

/** The same place above the first message box, before a direct conversation exists. */
export function WorkReviewAsks({ agent, title }: { agent: Agent; title?: string }) {
	const questions = useAgentAttention(useShallow(({ waitingReviews }) =>
		agentBackendProfileId(agent) === "local" ? waitingReviews.filter((q) => q.authorId === agent.id) : [],
	));
	const actions = useAgentAttention(useShallow(({ appWrites }) =>
		appWrites.filter((request) => appWriteFor(agent, request)),
	));
	if (!questions.length && !actions.length) return null;
	const agentName = title || agent.displayName || agent.name;
	// A new revision restarts the press guard while the PR keeps its draft and focus.
	const stack = [
		...actions.map(({ id, status }) => [id, status].join(":")),
		...questions.map(({ id, head, readerId, authority }) => [authority.revision, id, head, readerId].join(":")),
	];
	return (
		<AsksPlace>
			<div className="flex max-h-[65vh] flex-col gap-2 overflow-y-auto">
				{actions.filter((request) => !request.ruleId).map((request) => (
					<WorkAppWrite key={request.id} request={request} requester={agent} agentName={agentName} stack={stack} />
				))}
				{questions.map((question) => (
					<WorkWaitingReview
						key={JSON.stringify([question.authority.revision, question.authorId, question.readerId, question.url])}
						question={question}
						author={agentName}
						projectId={agent.projectId}
						stack={stack}
					/>
				))}
				<WorkAppWriteHistory actions={actions} agent={agentName} />
			</div>
		</AsksPlace>
	);
}

/** A terminal agent's request, as the Host reports it beside its runtime. */
function TerminalAgentAsks({
	agent,
	title,
	line,
	onOpenTerminal,
}: {
	agent: Agent;
	title?: string;
	line: ReactNode;
	onOpenTerminal?: (() => void) | null;
}) {
	const { runtime, state } = useNativeAgentResponseState(agent);
	const limitReached = useAgentAttention((s) => s.recoveryLimits[agent.id]);
	const waitedLimit = useAgentAttention((s) => s.waitedLimits[agent.id]);
	// This conversation's one answer, kept for the agent's terminal
	// generation as its Chat keeps its own.
	const [requestAnswer, setRequestAnswer] =
		useRuntimeOwnedValue<NativeAgentRequestAnswer>(
			nativeAgentChatOwnerKey(agent),
		);
	const requests = useNativeAgentRequests(agent, runtime, {
		requestAnswer,
		setRequestAnswer,
	});
	if (requests.approval || requests.question || requests.resumeChoice) {
		return (
			<AsksPlace>
				<NativeAgentRequestCards
					requests={requests}
					onContinueInTerminal={
						onOpenTerminal === null
							? undefined
							: (onOpenTerminal ??
								(() => void openAgentSessionWindow(agent.id, title)))
					}
				/>
			</AsksPlace>
		);
	}
	const waits = state === "waiting" && goesOnElsewhere(agent.provider, true);
	const matchedLimit = matchedLimitReached(runtime, waits ? waitedLimit : limitReached);
	const failure =
		isFailedDisplayState(state) || state === "input" || (waits && matchedLimit)
			? terminalTurnFailure(runtime, matchedLimit)
			: undefined;
	if (failure && stoppedAtLimit(failure.reason)) {
		// Going on would stop at the limit again. Its host's own terminal
		// changes the account of an agent without a backend.
		return signsInOnItsHost(agent) ? (
			line
		) : (
			<TerminalAgentFailedTurn
				agent={agent}
				failure={failure}
				line={line}
				onlyOffered={waits}
				terminalResetAtMs={matchedLimit?.resetsAtMs}
			/>
		);
	}
	if (state === "error") return <WorkStoppedAgent agent={agent}>{line}</WorkStoppedAgent>;
	// Answered from here: the line would still name the wait until the agent
	// takes the answer up.
	const answered =
		requestAnswer?.state === "sent" &&
		runtime?.lifecycle === "running" &&
		runtime.attention !== "none" &&
		requestAnswer.attentionId === runtime.attentionId;
	return answered ? null : line;
}

/** The waits a Chat Agent's session holds a request for. */
const ASKS: ReadonlySet<AgentDisplayState> = new Set(["blocked", "input"]);

/** A Chat Agent's request, as its session holds it. The session is read
 * only while the agent waits on an approval, an answer or its limit's reset, or
 * its turn failed. */
function ChatAgentAsks({
	agent,
	profile,
	line,
}: {
	agent: Agent;
	profile: AgentStructuredInteractionProfileV1;
	line: ReactNode;
}) {
	const { state } = useAgentDisplayState(agent);
	const waits = useAgentAttention(
		({ recoveryWaits, recoveryFaults }) =>
			state === "waiting" &&
			goesOnElsewhere(agent.provider, false) &&
			recoveryWaits[agent.id] !== undefined &&
			recoveryFaults[agent.id] === undefined,
	);
	if (isFailedDisplayState(state) || waits)
		return <ChatAgentFailedTurn agent={agent} profile={profile} line={line} onlyOffered={waits} />;
	return ASKS.has(state) ? (
		<ChatAgentSessionAsks agentId={agent.id} profile={profile} line={line} />
	) : (
		line
	);
}

/** An unlisted headless Chat agent's request, read through the same session
 * and card as a listed Chat agent once its backend's activity feed reports
 * that it waits on its person. */
function UnlistedChatAgentAsks({
	profile,
	agentId,
	line,
}: {
	profile: string;
	agentId: string;
	line: ReactNode;
}) {
	const activity = useUnlistedChatActivity(profile, agentId);
	const interactionSessionId = activity?.interactionSessionId;
	const chatProfile = useMemo(
		() =>
			interactionSessionId === undefined
				? undefined
				: unlistedChatProfile(profile, { interactionSessionId }),
		[profile, interactionSessionId],
	);
	if (!activity || !chatProfile) return line;
	const state = structuredActivityDisplayState(activity);
	return ASKS.has(state) ? (
		<ChatAgentSessionAsks agentId={agentId} profile={chatProfile} line={line} />
	) : (
		line
	);
}

/** Why a Chat Agent's last turn failed and what helps, as its pane says it
 * (#4284), also while the work beside says it too (#4493): the person reads
 * this conversation. The line where its session holds no reason. */
function ChatAgentFailedTurn({
	agent,
	profile,
	line,
	onlyOffered,
}: {
	agent: Agent;
	profile: AgentStructuredInteractionProfileV1;
	line: ReactNode;
	/** It goes on by itself after the reset (#4621): the line stays while there
	 * is no model or other provider to go on with now. */
	onlyOffered: boolean;
}) {
	const session = useAgentChatSession(agent.id, profile);
	const failure = session.activeTurn
		? undefined
		: latestTurnFailure(session.page?.latestFailure, session.page?.rows);
	const { disabled, launchSelection } = useWorkChatComposerInputs(agent, session);
	const model = presentedModel(launchSelection?.presentation);
	const presented = launchSelection?.presentation;
	const move = useWorkFailedTurnSwitch(
		agent,
		failure,
		session.page?.recovery,
		model,
		undefined,
		presented?.loaded ? presented.permissionMode : undefined,
	);
	const recovery = { ...useWorkTurnRecovery(agent, failure?.createdAtMs), ...move.recovery };
	const goOn = useGoOn(agent, failure?.itemId);
	// A cloud conversation has no launch selection to change here.
	const goOnWithModel = useWorkGoOnWithModel(agent, launchSelection && move.recovery.limit, goOn);
	if (onlyOffered && !goOnWithModel && !move.recovery.goOnWith && !move.recovery.moveFailure) return line;
	// No turn failed: the agent's runtime ended, or a message waits for it.
	const exit = currentProviderExit(session);
	if (exit)
		return (
			<AsksPlace>
				<ChatProviderExitNotice
					exit={exit}
					session={session}
					sendRefused={false}
					disabled={disabled || session.phase !== "ready" || session.reconnecting}
				/>
			</AsksPlace>
		);
	if (!failure) return line;
	const reason = presentTurnFailure(failure.reason, failure.cause);
	const closed = disabled || launchSelection?.presentation.switching === true;
	const { available, sent } = unconfirmedToSendAgain(session, closed);
	const resends = canResendFailedTurn(session, closed || session.liveText.read().length > 0);
	// A conversation too long for its model would stop at once again.
	const goesOn =
		failure.reason !== "context_window_exceeded" &&
		failure.itemId !== session.resentFailureItemId &&
		session.queuedMessages.length === 0;
	// An agent that never got the message would go on with older work.
	const more = reason.unconfirmed ? (["send_again"] as const) : goesOn ? (["go_on"] as const) : [];
	const said = { ...reason, recoveries: [...reason.recoveries, ...more] };
	return (
		<FailedTurnCard
			said={said}
			failedAtMs={failure.createdAtMs}
			recovery={{ ...recovery, goOnWithModel }}
			move={move}
			choosesModel={launchSelection !== undefined}
			// Why a send did not go is said under the failure.
			resend={resends ? () => void session.resendFailedTurn().catch(() => {}) : undefined}
			heldDeleted={failedTurnHeldDeleted(session)}
			goOn={closed ? undefined : goOn}
			clientMessageId={session.page?.rows.find(({ item }) => item.itemId === failure.itemId)?.item.clientMessageId}
			sendAgainFor={available.size ? new Set(available.keys()) : undefined}
			sentAgain={sent}
			sendAgain={(id) => void session.sendUnconfirmedAgain(id).catch(() => {})}
		>
			{session.actionError && (
				<ActionErrorText
					className="mt-0.5 basis-full"
					presentation={presentActionError(session.actionError)}
				/>
			)}
		</FailedTurnCard>
	);
}

/** The limit a terminal agent stopped at, as its Host or backend says, with
 * the ways on a Chat's card has (#4493, #4592). */
function TerminalAgentFailedTurn({
	agent,
	failure,
	line,
	onlyOffered,
	terminalResetAtMs,
}: {
	agent: Agent;
	failure: LatestTurnFailure;
	line: ReactNode;
	/** As `ChatAgentFailedTurn`'s. */
	onlyOffered: boolean;
	terminalResetAtMs?: number;
}) {
	const { launch } = useWorkLaunchSelection(agent);
	const now = useAppAgentNow(agent.id, undefined);
	const move = useWorkFailedTurnSwitch(
		agent,
		failure,
		undefined,
		launch?.loaded ? launch.model : null,
		terminalResetAtMs,
		launch?.loaded ? launch.permissionMode : undefined,
	);
	const goOnWithModel = useWorkGoOnWithModel(agent, move.recovery.limit, useTerminalGoOn(agent));
	const recovery = { ...useWorkTurnRecovery(agent, failure.createdAtMs), ...move.recovery, goOnWithModel };
	if (onlyOffered && !goOnWithModel && !move.recovery.goOnWith && !move.recovery.moveFailure) return line;
	return (
		<FailedTurnCard
			said={presentTurnFailure(failure.reason, failure.cause)}
			failedAtMs={failure.createdAtMs}
			reported={now?.kind === "waits" ? now.reported : undefined}
			recovery={recovery}
			move={move}
			choosesModel={launch !== undefined}
		/>
	);
}

/** The card of a failed turn: why, what its last way on came to, and the ways
 * on. */
function FailedTurnCard({
	said,
	failedAtMs,
	reported,
	recovery,
	move,
	choosesModel,
	resend,
	heldDeleted,
	goOn,
	clientMessageId,
	sendAgainFor,
	sentAgain,
	sendAgain,
	children,
}: {
	said: TurnFailurePresentation;
	failedAtMs: number;
	/** What the agent's program says of itself. */
	reported?: string;
	recovery: ChatTurnFailureRecovery;
	move: ReturnType<typeof useWorkFailedTurnSwitch>;
	choosesModel: boolean;
	resend?: () => void;
	heldDeleted?: string;
	goOn?: ChatGoOn;
	clientMessageId?: string | null;
	sendAgainFor?: ReadonlySet<string>;
	sentAgain?: ReadonlySet<string>;
	sendAgain?: (clientMessageId: string) => void;
	children?: ReactNode;
}) {
	return (
		<ChatTurnFailureSurfaceProvider
			recovery={recovery}
			// About holds the agent's model, as it does its account.
			openModelPicker={choosesModel ? recovery.chooseAccount : undefined}
			resend={resend}
			heldDeleted={heldDeleted}
			goOn={goOn}
			sendAgainFor={sendAgainFor}
			sentAgain={sentAgain}
			sendAgain={sendAgain}
		>
			<FailedTurnBar
				failure={limitedTurnFailure(said, recovery)}
				clientMessageId={clientMessageId}
				// One time is enough: when it goes on, else when it stopped.
				stop={recovery.limit?.resetsAtMs === undefined ? { sinceMs: failedAtMs } : undefined}
				reported={reported}
			>
				{recovery.answered && (
					<span className="mt-0.5 basis-full text-muted-foreground">{t("agents.row.switchingAccount")}</span>
				)}
				{move.note && (
					<span className="mt-0.5 basis-full text-muted-foreground">{move.note}</span>
				)}
				{move.confirmation && <div className="mt-1 basis-full">{move.confirmation}</div>}
				{children}
			</FailedTurnBar>
			{move.dialog}
		</ChatTurnFailureSurfaceProvider>
	);
}

function ChatAgentSessionAsks({
	agentId,
	profile,
	line,
}: {
	agentId: string;
	profile: AgentStructuredInteractionProfileV1;
	line: ReactNode;
}) {
	const session = useAgentChatSession(agentId, profile);
	const pending = session.page?.pendingRequests ?? [];
	if (pending.length === 0) return line;
	return (
		<AsksPlace>
			<div className="flex flex-col gap-2">
				{pending.map((request) => (
					<AgentChatPendingAnswer
						key={request.request.requestId}
						session={session}
						pending={request}
					/>
				))}
			</div>
		</AsksPlace>
	);
}

/** Where the card sits: level with the box under it, as in a Chat. */
function AsksPlace({ children }: { children: ReactNode }) {
	return (
		<div
			data-slot="work-agent-asks"
			className="shrink-0 px-2 pt-1 pb-1.5 @2xl/chat:px-3"
		>
			{children}
		</div>
	);
}
