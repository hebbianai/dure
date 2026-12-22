import { type ReactNode, useEffect, useRef } from "react";
import { ChatFileLinks } from "@/components/agents/chat/ChatFileLinks";
import { ChatMarkdown } from "@/components/agents/chat/ChatMarkdown";
import { NativeAgentChatView } from "@/components/agents/NativeAgentChatView";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import { useNativeAgentChatState } from "@/components/agents/useNativeAgentChatState";
import { useRuntimeOwnedValue } from "@/components/agents/useRuntimeOwnedValue";
import { Button } from "@/components/ui/button";
import { useInterfaceMode } from "@/components/workspace/useInterfaceMode";
import type { AgentLaunchSelectionSurface } from "@/lib/agents/agentLaunchSelectionSurface";
import type { NativeAgentRehostSurface } from "@/lib/agents/agentRehostSurface";
import { agentRuntimePresentationOwnerKey } from "@/lib/agents/agentRuntimePresentationOwner";
import { nativeAgentChatOwnerKey } from "@/lib/agents/chat/nativeAgentChat";
import { nativeAgentChatRest } from "@/lib/agents/chat/nativeAgentComposer";
import type { NativeAgentViewPort } from "@/lib/agents/chatHandover";
import { nativeConversationRecord } from "@/lib/agents/nativeConversationView";
import { nativeFinalResponse } from "@/lib/agents/nativeFinalResponse";
import { t } from "@/lib/i18n";
import { readProviderConversationTranscript } from "@/lib/ipc/conversations";
import type { Agent } from "@/types";

/** Both docked and detached panes keep the same native terminal mounted and
 * sized. Only its presentation is covered; input/recovery never changes owners.
 * The View menu flips it to the Conversation; that choice is remembered per
 * Agent and never switches the runtime. Leaving the Conversation goes through
 * the same `setView` as the toolbar's View menu on this surface. */
export function NativeAgentResponseView({
	agent,
	disabled = false,
	shown,
	paneId,
	launchSelection,
	rehostSurface,
	setView,
	children,
}: {
	agent: Agent;
	disabled?: boolean;
	/** The pane is its group's shown tab. */
	shown?: boolean;
	/** The pane this view presents the agent in, when it is one in this
	 * window. */
	paneId?: string;
	/** The launch pills the toolbar shows over the terminal; the
	 * Conversation's composer shows them instead while it is presented. */
	launchSelection?: AgentLaunchSelectionSurface;
	/** Mirrored pre-update Host rehost strip for a large window. */
	rehostSurface?: NativeAgentRehostSurface;
	setView: NativeAgentViewPort["setView"];
	children: ReactNode;
}) {
	const mode = useInterfaceMode();
	const { enabled, runtime, state, view } = useNativeAgentResponseState(agent);
	// The pane shows only the running session's conversation.
	const record = nativeConversationRecord(agent, runtime, state, disabled);
	const live = record?.kind === "live" ? record : undefined;
	const provider = live?.source.provider;
	const conversationId = live?.source.conversationId;
	const count = runtime?.turnCompletedCount;
	const ownerKey = JSON.stringify([
		agentRuntimePresentationOwnerKey(agent),
		conversationId,
		runtime?.terminalEpoch,
		count,
		state,
	]);
	const [response, setResponse] = useRuntimeOwnedValue<string | null>(ownerKey);
	const [revealed, setRevealed] = useRuntimeOwnedValue<string>(ownerKey);
	// The conversation's runtime state is owned here, keyed to the Agent's
	// recorded conversation rather than the live runtime projection, so a
	// momentary drop of the projection does not forget a sent prompt.
	const chat = useNativeAgentChatState(
		nativeAgentChatOwnerKey(agent),
		nativeAgentChatRest({ runtime, state }),
	);
	const conversation = view === "conversation" ? live : undefined;
	// The final-response presentation stays a Pro setting; the Conversation
	// view itself is offered in Basic and Pro alike.
	const eligible =
		live !== undefined &&
		mode === "pro" &&
		enabled &&
		runtime?.attention === "none" &&
		(state === "working" || state === "waiting");
	const completed = count !== undefined && /^[1-9]\d*$/.test(count);
	const shouldRead = Boolean(
		!conversation && eligible && completed && state === "waiting",
	);

	useEffect(() => {
		if (!shouldRead || !provider || !conversationId) return;
		let current = true;
		void readProviderConversationTranscript(provider, conversationId)
			.then((transcript) =>
				nativeFinalResponse(
					{
						kind: "local",
						agentId: agent.id,
						provider,
						conversationId,
					},
					transcript,
				),
			)
			.then((text) => {
				if (current) setResponse(text);
			})
			.catch(() => {
				if (current) setResponse(null);
			});
		return () => {
			current = false;
		};
	}, [shouldRead, provider, conversationId, agent.id, setResponse]);

	// Revealing the native prompt lasts until the next work/completion state.
	// There is no terminal text parsing, keyboard interception, or runtime switch.
	const responseCovered = Boolean(
		!conversation &&
			eligible &&
			revealed !== state &&
			(state === "working" || (completed && response !== null)),
	);
	// An explicit request for the terminal shows the terminal itself, not the
	// final-response overlay that would otherwise cover it.
	const previousView = useRef(view);
	useEffect(() => {
		if (previousView.current === "conversation" && view === "terminal") {
			setRevealed(state);
		}
		previousView.current = view;
	}, [view, state, setRevealed]);
	const covered = responseCovered || conversation !== undefined;
	return (
		<div className="flex h-full min-h-0 flex-col">
			<div className="relative min-h-0 flex-1">
				<div
					className="h-full"
					inert={covered}
					aria-hidden={covered || undefined}
					style={covered ? { visibility: "hidden" } : undefined}
				>
					{children}
				</div>
				{conversation && (
					<ChatFileLinks agent={agent}>
						<NativeAgentChatView
							agent={agent}
							record={conversation}
							state={state}
							chat={chat}
							shown={shown}
							paneId={paneId}
							launchSelection={launchSelection}
							rehostSurface={rehostSurface}
							onContinueInTerminal={() => {
								void setView("terminal").catch((error) =>
									console.warn("[native-view] could not show the terminal", error),
								);
							}}
						/>
					</ChatFileLinks>
				)}
				{responseCovered && (
					<section
						className="absolute inset-0 flex min-h-0 flex-col bg-surface-terminal p-4"
						aria-label={t("settings.terminal.finalResponseOnly.title")}
					>
						<div
							role="region"
							aria-label={t("settings.terminal.finalResponseOnly.title")}
							className="min-h-0 flex-1 overflow-auto text-sm leading-relaxed"
						>
							{state === "working" ? (
								<p role="status" className="text-muted-foreground">
									{t("common.working")}
								</p>
							) : response === undefined ? (
								<p role="status" className="text-muted-foreground">
									{t("common.loading")}
								</p>
							) : (
								<ChatFileLinks agent={agent}>
									<ChatMarkdown markdown={response ?? ""} />
								</ChatFileLinks>
							)}
						</div>
						<Button
							variant="outline"
							size="sm"
							className="mt-3 self-start"
							onClick={() => setRevealed(state)}
						>
							{t("agents.finalResponse.continueInTerminal")}
						</Button>
					</section>
				)}
			</div>
		</div>
	);
}
