// What the agent of a direct conversation asks its person, at the bottom of
// the conversation (#3085): the card its Chat shows, answered the same way,
// in place of the line that names the wait. Once the request is answered or
// ends, anywhere, its card goes on every surface, as in Chat. With no
// request, or one its backend does not say, the line of what the agent does
// now stays (TeamAgentNow).
import type { ReactNode } from "react";
import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { AgentChatPendingAnswer } from "@/components/agents/chat/AgentChatPendingAnswer";
import { ChatProviderExitNotice } from "@/components/agents/chat/ChatProviderExitNotice";
import {
	type ChatTurnFailureRecovery,
	ChatTurnFailureSurfaceProvider,
} from "@/components/agents/chat/ChatTurnFailureActions";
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
import { useAppAgentNow } from "@/components/team/useAgentNow";
import { signsInOnItsHost } from "@/components/work/WorkAccount";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import { useWorkChatComposerInputs } from "@/components/work/useWorkChatComposerInputs";
import { useWorkFailedTurnSwitch } from "@/components/work/useWorkFailedTurnSwitch";
import { useWorkTurnRecovery } from "@/components/work/useWorkTurnRecovery";
import { currentLang, t } from "@/lib/i18n";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { presentActionError } from "@/lib/agents/chat/actionErrorPresentation";
import { currentProviderExit } from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { canResendFailedTurn } from "@/lib/agents/chat/failedTurnResend";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import type { NativeAgentRequestAnswer } from "@/lib/agents/chat/nativeAgentPendingRequest";
import { type LatestTurnFailure, latestTurnFailure } from "@/lib/agents/chat/turnFailureCause";
import { presentTurnFailure, stoppedByLimit } from "@/lib/agents/chat/turnFailureReason";
import { presentedModel } from "@/lib/agents/agentLaunchSelectionSurface";
import { terminalTurnFailure } from "@/lib/agents/terminalTurnFailure";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";
import type { Agent } from "@/types";

export function WorkAgentAsks({
	agent,
	title,
	line,
	onOpenTerminal,
}: {
	/** The app's agent the conversation is with, while the card is the
	 * conversation's to show; absent for one the app doesn't run, and while
	 * its work beside shows the card, which keeps the line. */
	agent?: Agent;
	/** What the conversation calls the agent, for its terminal's window. */
	title?: string;
	/** The line of what the agent does now. */
	line: ReactNode;
	/** Opens this agent's terminal view in place when a request can only be
	 * answered in the terminal; falls back to the agent's large window. Null
	 * while that terminal shows already: the card offers no way there. */
	onOpenTerminal?: (() => void) | null;
}) {
	const target = agent && agentSessionWindowTarget(agent);
	if (!agent || !target) return line;
	return target.kind === "chat" ? (
		<ChatAgentAsks agent={agent} profile={target.profile} line={line} />
	) : (
		<TerminalAgentAsks
			agent={agent}
			title={title}
			line={line}
			onOpenTerminal={onOpenTerminal}
		/>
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
	if (requests.approval || requests.question) {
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
	// Answered from here: the line would still name the wait until the agent
	// takes the answer up.
	const answered =
		requestAnswer?.state === "sent" &&
		runtime?.lifecycle === "running" &&
		runtime.attention !== "none" &&
		requestAnswer.attentionId === runtime.attentionId;
	if (answered) return null;
	const failure = state === "error" ? terminalTurnFailure(runtime) : undefined;
	// Its host's own terminal changes the account of an agent without a backend.
	return failure && !signsInOnItsHost(agent) ? (
		<TerminalAgentFailedTurn agent={agent} failure={failure} />
	) : (
		line
	);
}

/** The waits a Chat Agent's session holds a request for. */
const ASKS: ReadonlySet<AgentDisplayState> = new Set(["blocked", "input"]);

/** A Chat Agent's request, as its session holds it. The session is read
 * only while the agent waits on an approval or an answer, or its turn failed. */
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
	if (state === "error") return <ChatAgentFailedTurn agent={agent} profile={profile} line={line} />;
	return ASKS.has(state) ? (
		<ChatAgentSessionAsks agent={agent} profile={profile} line={line} />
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
}: {
	agent: Agent;
	profile: AgentStructuredInteractionProfileV1;
	line: ReactNode;
}) {
	const session = useAgentChatSession(agent.id, profile);
	const failure = session.activeTurn
		? undefined
		: latestTurnFailure(session.page?.latestFailure, session.page?.rows);
	const { disabled, launchSelection } = useWorkChatComposerInputs(agent, session);
	const model = presentedModel(launchSelection?.presentation);
	const move = useWorkFailedTurnSwitch(agent, failure, session.page?.recovery, model);
	const recovery = { ...useWorkTurnRecovery(agent, failure?.createdAtMs), ...move.recovery };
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
	const closed = disabled || launchSelection?.presentation.switching === true;
	const resends = canResendFailedTurn(session, closed || session.liveText.read().length > 0);
	return (
		<FailedTurnCard
			failure={failure}
			recovery={recovery}
			move={move}
			choosesModel={launchSelection !== undefined}
			// Why a send did not go is said under the failure.
			resend={resends ? () => void session.resendFailedTurn().catch(() => {}) : undefined}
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

/** Why a terminal agent's last turn failed, as its Host says, with the ways
 * on a Chat's card has (#4493). */
function TerminalAgentFailedTurn({ agent, failure }: { agent: Agent; failure: LatestTurnFailure }) {
	const { launch } = useWorkLaunchSelection(agent);
	const now = useAppAgentNow(agent.id, undefined);
	const move = useWorkFailedTurnSwitch(agent, failure, undefined, launch?.loaded ? launch.model : null);
	const recovery = { ...useWorkTurnRecovery(agent, failure.createdAtMs), ...move.recovery };
	return (
		<FailedTurnCard
			failure={failure}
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
	failure,
	reported,
	recovery,
	move,
	choosesModel,
	resend,
	children,
}: {
	failure: LatestTurnFailure;
	/** What the agent's program says of itself. */
	reported?: string;
	recovery: ChatTurnFailureRecovery;
	move: ReturnType<typeof useWorkFailedTurnSwitch>;
	choosesModel: boolean;
	resend?: () => void;
	children?: ReactNode;
}) {
	const said = presentTurnFailure(failure.reason, failure.cause);
	const presentation = recovery.limit ? stoppedByLimit(said, recovery.limit, currentLang()) : said;
	return (
		<ChatTurnFailureSurfaceProvider
			recovery={recovery}
			// About holds the agent's model, as it does its account.
			openModelPicker={choosesModel ? recovery.chooseAccount : undefined}
			resend={resend}
		>
			<FailedTurnBar failure={presentation} reported={reported}>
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
	agent,
	profile,
	line,
}: {
	agent: Agent;
	profile: AgentStructuredInteractionProfileV1;
	line: ReactNode;
}) {
	const session = useAgentChatSession(agent.id, profile);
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
