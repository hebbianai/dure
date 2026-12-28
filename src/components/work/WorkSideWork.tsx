import { type RefObject, useEffect, useRef, useState } from "react";
import { AgentRuntimeProfileSwitch } from "@/components/agents/AgentRuntimeProfileSwitch";
import { AgentViewControl } from "@/components/agents/AgentViewControl";
import { AgentChatPendingAnswer } from "@/components/agents/chat/AgentChatPendingAnswer";
import { useAgentChatSession } from "@/components/agents/chat/useAgentChatSession";
import {
	NativeAgentRequestCards,
	useNativeAgentRequests,
} from "@/components/agents/NativeAgentRequestCards";
import { useNativeAgentQuestionAnswering } from "@/components/agents/useNativeAgentQuestionAnswering";
import { useRuntimeOwnedValue } from "@/components/agents/useRuntimeOwnedValue";
import { useWorkSideWork } from "@/components/work/useWorkSideWork";
import { WorkBackgroundWork } from "@/components/work/WorkBackgroundWork";
import { WorkConversation } from "@/components/work/WorkConversation";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import type { NativeAgentRequestAnswer } from "@/lib/agents/chat/nativeAgentPendingRequest";
import { nativeAgentRequests } from "@/lib/agents/chat/nativeAgentRequests";
import {
	agentChangeWaits,
	agentWaitingChange,
} from "@/lib/agents/agentRuntimeAtRest";
import type { NativeAgentViewV1 } from "@/lib/agents/chatHandover";
import { useWaitingChatMove } from "@/lib/agents/chatHandoverRuntime";
import { t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { Agent } from "@/types";

/** The agent's terminal shows over a conversation it can go back to, or is all
 * there is to show. */
export type WorkSideTerminalShown = "over_conversation" | "alone";

const CHAT_ATTENTION_STATES: ReadonlySet<AgentDisplayState> = new Set([
	"blocked",
	"input",
]);

function useFocusTopCard(
	ref: RefObject<HTMLDivElement | null>,
	active: boolean,
	token: number | undefined,
) {
	const focusedToken = useRef<number | undefined>(undefined);
	useEffect(() => {
		if (!active || token === undefined || focusedToken.current === token) {
			return;
		}
		const target = ref.current?.querySelector<HTMLElement>(
			'button:not([disabled]):not([aria-disabled="true"]), [role="radio"]:not([aria-disabled="true"]), input:not([disabled])',
		);
		if (!target) return;
		focusedToken.current = token;
		target.focus({ preventScroll: true });
	}, [ref, active, token]);
}

/** Header controls for the Work side panel's Work tab (#2651): reuses the
 * existing chat/terminal view switch (`AgentRuntimeProfileSwitch` or
 * `AgentViewControl`) to switch this agent to its terminal view in place, as
 * an icon with its name on hover. */
export function WorkSideWorkActions({
	agent,
	nativeView,
	transitioning,
	onSelectNativeView,
	onTransitioningChange,
	terminalAlone = false,
}: {
	agent: Agent;
	nativeView: NativeAgentViewV1 | undefined;
	transitioning: boolean;
	onSelectNativeView: (view: NativeAgentViewV1) => void;
	onTransitioningChange: (busy: boolean) => void;
	/** The terminal shows for want of a conversation to read. */
	terminalAlone?: boolean;
}) {
	const {
		surface,
		switchChatToTerminal,
		nativeViewPort,
	} = useWorkSideWork({
		agent,
		nativeView,
		transitioning,
		onSelectNativeView,
	});
	const runtimeOwnerKey = agentRuntimePresentationOwnerKey(agent);
	const changeWaits = agentChangeWaits(agent);
	const waitingChat = useWaitingChatMove(agent);
	return (
		<>
			{surface.kind === "chat" && surface.canSwitchToTerminal && (
				<AgentRuntimeProfileSwitch
					key={`work-side-profile:${runtimeOwnerKey}`}
					target="terminal"
					reveal={1}
					disabled={transitioning || changeWaits}
					disabledTitle={
						changeWaits
							? t("agents.runtime.finishCredentialSwitchFirst")
							: transitioning
								? t("common.loading")
								: undefined
					}
					onSwitchingChange={onTransitioningChange}
					onSwitch={switchChatToTerminal}
				/>
			)}
			{surface.kind === "terminal" && surface.canSwitchView && (
				<AgentViewControl
					key={`work-side-view:${runtimeOwnerKey}`}
					agentId={agent.id}
					view={terminalAlone ? "terminal" : surface.presentedView}
					pending={waitingChat}
					conversationOffered={surface.conversationOffered}
					conversationAvailable={surface.conversationAvailable && !terminalAlone}
					chatAvailable={surface.chatAvailable}
					direct
					reveal={1}
					disabled={transitioning}
					disabledTitle={transitioning ? t("common.loading") : undefined}
					chatDisabledTitle={
						agentWaitingChange(agent)?.owner === "app"
							? t("agents.runtime.finishCredentialSwitchFirst")
							: undefined
					}
					port={nativeViewPort}
					onSwitchingChange={onTransitioningChange}
				/>
			)}
		</>
	);
}

/** Pinned answerable card for a structured Chat agent's pending approval or
 * question at the top of the Work tab. Only leases the session while the agent
 * is waiting on an approval/question or was opened specifically for its card. */
function ChatTopAttentionCard({
	agent,
	profile,
	focusCardToken,
}: {
	agent: Agent;
	profile: AgentStructuredInteractionProfileV1;
	focusCardToken?: number;
}) {
	const session = useAgentChatSession(agent.id, profile);
	const pending = session.page?.pendingRequests ?? [];
	const cardRef = useRef<HTMLDivElement>(null);
	useFocusTopCard(cardRef, pending.length > 0, focusCardToken);
	if (pending.length === 0) return null;
	return (
		<div
			ref={cardRef}
			data-slot="work-side-attention-card"
			className="flex shrink-0 flex-col gap-2 border-b border-glass-hairline px-3 py-2.5"
		>
			{pending.map((request) => (
				<AgentChatPendingAnswer
					key={request.request.requestId}
					session={session}
					pending={request}
				/>
			))}
		</div>
	);
}

/** Pinned answerable `#3091`/`#3085` card for a native terminal agent at the
 * top of the Work tab so its action buttons are immediately visible without
 * scrolling when Work can answer the request. */
function NativeTopAttentionCard({
	agent,
	runtime,
	onShowTerminal,
	focusCardToken,
}: {
	agent: Agent;
	runtime: HmuxAgentRuntimeState | undefined;
	onShowTerminal: () => void;
	focusCardToken?: number;
}) {
	const [requestAnswer, setRequestAnswer] =
		useRuntimeOwnedValue<NativeAgentRequestAnswer>(
			nativeAgentChatOwnerKey(agent),
		);
	const requests = useNativeAgentRequests(agent, runtime, {
		requestAnswer,
		setRequestAnswer,
	});
	const cardRef = useRef<HTMLDivElement>(null);
	useFocusTopCard(cardRef, requests.answersHere, focusCardToken);
	if (!requests.answersHere && !requests.stage) return null;
	return (
		<div
			ref={cardRef}
			data-slot="work-side-attention-card"
			className="shrink-0 border-b border-glass-hairline px-3 py-2.5"
		>
			<NativeAgentRequestCards
				requests={requests}
				onContinueInTerminal={onShowTerminal}
			/>
		</div>
	);
}

/** The Work tab of a conversation's right side (#2651): pins any answerable
 * approval/question card at the top, followed by the agent's own session with
 * its own message box (same send path, draft, and queue as its Chat) or its
 * live terminal when switched to Terminal in place. */
export function WorkSideWork({
	agent,
	nativeView,
	transitioning = false,
	onSelectNativeView,
	onTerminalShown,
	focusCardToken,
	focusTerminalToken,
}: {
	agent: Agent;
	nativeView?: NativeAgentViewV1;
	transitioning?: boolean;
	onSelectNativeView: (view: NativeAgentViewV1) => void;
	/** Says what the terminal stands for while it shows here. Keep it stable. */
	onTerminalShown?: (shown: WorkSideTerminalShown | undefined) => void;
	focusCardToken?: number;
	focusTerminalToken?: number;
}) {
	const {
		surface,
		runtime,
		displayState,
		paneId,
		openLargeWindow,
		showTerminalInPlace,
	} = useWorkSideWork({
		agent,
		nativeView,
		transitioning,
		onSelectNativeView,
	});
	const [readable, setReadable] = useState<boolean>();
	const terminalShown =
		surface.kind !== "terminal"
			? undefined
			: readable === false || (surface.showsTerminal && !surface.conversationAvailable)
				? "alone"
				: surface.showsTerminal
					? "over_conversation"
					: undefined;
	useEffect(() => {
		onTerminalShown?.(terminalShown);
		return () => onTerminalShown?.(undefined);
	}, [onTerminalShown, terminalShown]);
	const { backend, answering } = useNativeAgentQuestionAnswering(agent, runtime);
	const request = nativeAgentRequests(runtime, undefined, backend, answering);
	// An SSH agent has no transcript view. Work still moves its answerable
	// card here, unless the person chose the terminal itself.
	const showNativeTopCard =
		surface.kind === "terminal" &&
		(surface.showsTerminal
			? !surface.conversationOffered && !surface.forceTerminal && request.answersHere
			: request.answersHere || request.stage !== undefined);
	const showChatTopCard =
		surface.kind === "chat" &&
		(CHAT_ATTENTION_STATES.has(displayState) || focusCardToken !== undefined);
	return (
		<div data-slot="work-side-work" className="flex min-h-0 flex-1 flex-col">
			{showNativeTopCard && (
				<NativeTopAttentionCard
					agent={agent}
					runtime={runtime}
					onShowTerminal={showTerminalInPlace}
					focusCardToken={focusCardToken}
				/>
			)}
			{showChatTopCard && (
				<ChatTopAttentionCard
					agent={agent}
					profile={surface.target.profile}
					focusCardToken={focusCardToken}
				/>
			)}
			<WorkBackgroundWork agent={agent} />
			<WorkConversation
				agent={agent}
				paneId={paneId}
				onOpenLargeWindow={openLargeWindow}
				composerPlaceholder={t("work.side.work.composerPlaceholder")}
				composerLabel={t("work.side.work.composerLabel")}
				composerHint={t("work.side.work.composerHint")}
				forceTerminal={surface.kind === "terminal" && surface.forceTerminal}
				onShowTerminal={
					surface.kind === "terminal" ? showTerminalInPlace : undefined
				}
				hideRequestCards={showNativeTopCard || showChatTopCard}
				focusTerminalToken={focusTerminalToken}
				onTranscriptReadable={setReadable}
			/>
		</div>
	);
}
