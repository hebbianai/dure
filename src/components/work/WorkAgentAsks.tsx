// What the agent of a direct conversation asks its person, at the bottom of
// the conversation (#3085): the card its Chat shows, answered the same way,
// in place of the line that names the wait. Once the request is answered
// anywhere, its card goes on every surface; one that ended without an
// answer closes with one sentence. With no request, or one its backend does
// not say, the line of what the agent does now stays (TeamAgentNow).
import { type ReactNode, useCallback, useEffect, useState } from "react";
import { AgentChatPendingAnswer } from "@/components/agents/chat/AgentChatPendingAnswer";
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
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import type { NativeAgentRequestAnswer } from "@/lib/agents/chat/nativeAgentPendingRequest";
import {
	type RequestsObserved,
	rememberShownRequest,
	type ShownRequestMemory,
} from "@/lib/agents/endedRequest";
import { t } from "@/lib/i18n";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import { openAgentSessionWindow } from "@/lib/workspace/window/windows";
import type { Agent } from "@/types";

export function WorkAgentAsks({
	agent,
	title,
	line,
}: {
	/** The app's agent the conversation is with; absent for one it doesn't
	 * run, which keeps the line. */
	agent?: Agent;
	/** What the conversation calls the agent, for its terminal's window. */
	title?: string;
	/** The line of what the agent does now. */
	line: ReactNode;
}) {
	const target = agent && agentSessionWindowTarget(agent);
	if (!agent || !target) return line;
	return target.kind === "chat" ? (
		<ChatAgentAsks agent={agent} profile={target.profile} line={line} />
	) : (
		<TerminalAgentAsks agent={agent} title={title} line={line} />
	);
}

/** A terminal agent's request, as the Host reports it beside its runtime. */
function TerminalAgentAsks({
	agent,
	title,
	line,
}: {
	agent: Agent;
	title?: string;
	line: ReactNode;
}) {
	const { runtime } = useNativeAgentResponseState(agent);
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
	const asked = requests.approval ?? requests.question;
	const running = runtime?.lifecycle === "running";
	const waitingOn =
		running &&
		(runtime.attention === "approval_required" ||
			runtime.attention === "input_required")
			? runtime.attentionId
			: undefined;
	const [memory, observe] = useShownRequestMemory();
	useObserved(observe, {
		...(asked && runtime
			? {
					shown: {
						requestId: asked.attentionId,
						generation: runtime.terminalEpoch,
					},
				}
			: {}),
		pending: waitingOn ? [waitingOn] : [],
		...(runtime ? { generation: runtime.terminalEpoch } : {}),
		exited: runtime?.lifecycle === "exited",
	});
	if (asked) {
		return (
			<AsksPlace>
				<NativeAgentRequestCards
					requests={requests}
					onContinueInTerminal={() =>
						void openAgentSessionWindow(agent.id, title)
					}
				/>
			</AsksPlace>
		);
	}
	// Answered from here: the line would still name the wait until the agent
	// takes the answer up.
	if (
		requestAnswer?.state === "sent" &&
		requestAnswer.attentionId === waitingOn
	) {
		return null;
	}
	return <NoRequest ended={memory?.ended === true} line={line} />;
}

/** The waits a Chat Agent's session holds a request for. */
const ASKS: ReadonlySet<AgentDisplayState> = new Set(["blocked", "input"]);

/** A Chat Agent's request, as its session holds it. The session is read
 * while the agent waits on an approval or an answer, and until the request
 * it showed is settled one way or the other. */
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
	const [memory, observe] = useShownRequestMemory();
	return ASKS.has(state) || (memory && !memory.ended) ? (
		<ChatAgentSessionAsks
			agent={agent}
			profile={profile}
			ended={memory?.ended === true}
			observe={observe}
			line={line}
		/>
	) : (
		<NoRequest ended={memory?.ended === true} line={line} />
	);
}

function ChatAgentSessionAsks({
	agent,
	profile,
	ended,
	observe,
	line,
}: {
	agent: Agent;
	profile: AgentStructuredInteractionProfileV1;
	ended: boolean;
	observe(observed: RequestsObserved): void;
	line: ReactNode;
}) {
	const session = useAgentChatSession(agent.id, profile);
	const page = session.page;
	const pending = page?.pendingRequests ?? [];
	const generation = page?.binding.runtime.runtimeGeneration;
	const first = pending[0];
	useObserved(observe, {
		...(first
			? {
					shown: {
						requestId: first.request.requestId,
						generation: first.runtime.runtimeGeneration,
					},
				}
			: {}),
		pending: pending.map(({ request }) => request.requestId),
		...(generation !== undefined ? { generation } : {}),
		exited: false,
	});
	if (pending.length === 0) return <NoRequest ended={ended} line={line} />;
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

/** No request now: the line, after the sentence that closes one that ended
 * without an answer. */
function NoRequest({ ended, line }: { ended: boolean; line: ReactNode }) {
	return (
		<>
			{ended && (
				<div className="shrink-0 px-2.5 pb-1 @2xl/chat:px-4">
					<p
						data-slot="work-request-ended"
						role="status"
						className="m-0 grid grid-cols-[1.5rem_minmax(0,1fr)] gap-x-2.5 text-[0.85em] text-muted-foreground"
					>
						<span className="col-start-2 min-w-0">
							{t("work.conversation.requestEnded")}
						</span>
					</p>
				</div>
			)}
			{line}
		</>
	);
}

/** The request shown here, kept until it is settled: forgotten once
 * answered, kept as ended once its session ended or restarted. */
function useShownRequestMemory() {
	const [memory, setMemory] = useState<ShownRequestMemory>();
	const observe = useCallback(
		(observed: RequestsObserved) =>
			setMemory((current) => rememberShownRequest(current, observed)),
		[],
	);
	return [memory, observe] as const;
}

/** Passes on what is observed each time it changes. */
function useObserved(
	observe: (observed: RequestsObserved) => void,
	observed: RequestsObserved,
) {
	const key = JSON.stringify(observed);
	useEffect(() => observe(JSON.parse(key) as RequestsObserved), [observe, key]);
}
