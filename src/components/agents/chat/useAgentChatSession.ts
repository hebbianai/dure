import {
	useCallback,
	useEffect,
	useMemo,
	useState,
	useSyncExternalStore,
} from "react";
import { useShallow } from "zustand/react/shallow";
import { useWorkspaceVisible } from "@/components/workspace/useWorkspaceVisible";
import type { StructuredAgentRuntimeProjectionGenerationV1 } from "@/lib/agents/agentRuntimeProjectionRecovery";
import type { AgentChatDraftIdentity } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import type { AgentChatSessionController } from "@/lib/agents/chat/agentChatSessionController";
import {
	acquireAgentChatSession,
	chatRuntimeWait,
} from "@/lib/agents/chat/agentChatSessionRuntime";
import {
	type AgentChatLiveText,
	hiddenChatSnapshotReader,
	type RestoreRetainedInput,
	type RestoreUnsentInput,
} from "@/lib/agents/chat/agentChatSessionView";
import type { AgentGoalUpdateV1 } from "@/lib/agents/chat/agentConversationContract";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { publishConversationTitle } from "@/lib/agents/chat/conversationPresentationState";
import { observedConversationTitle } from "@/lib/agents/chat/observedRuntimeFacts";
import {
	type StructuredAgentRuntimeTiers,
	structuredAgentWait,
} from "@/lib/agents/structuredAgentRuntime";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { useStore } from "@/store";

const DETACHED = {
	phase: "detached",
	reconnecting: false,
	sending: false,
	savingGoal: false,
	retryTurnAvailable: false,
	interrupting: false,
	loadingOlder: false,
	queuedMessages: [],
} as const;
const NO_LIVE_TEXT: ReturnType<AgentChatLiveText["read"]> = [];

/** A Chat Agent's shared session. Its component draws again when the session
 * changes, but not for each word of a running answer: `liveText` is for the
 * transcript to follow by itself. */
export function useAgentChatSession(
	agentId: string,
	profile: AgentStructuredInteractionProfileV1,
	onRuntimeInvalidated?: (
		generation: StructuredAgentRuntimeProjectionGenerationV1,
	) => boolean | Promise<boolean>,
	routeAuthority?: DureBackendRouteAuthorityV1,
) {
	const [owned, setOwned] = useState<
		AgentChatDraftIdentity & {
			controller: AgentChatSessionController;
			routeAuthority?: DureBackendRouteAuthorityV1;
		}
	>();
	const controller =
		owned?.agentId === agentId &&
		owned.backendProfileId === profile.backendProfileId &&
		owned.interactionSessionId === profile.interactionSessionId &&
		owned.routeAuthority === routeAuthority
			? owned.controller
			: undefined;
	useEffect(() => {
		const identity = {
			agentId,
			backendProfileId: profile.backendProfileId,
			interactionSessionId: profile.interactionSessionId,
		};
		const lease = acquireAgentChatSession({ ...identity, routeAuthority });
		const unsubscribeRuntimeInvalidation = onRuntimeInvalidated
			? lease.controller.subscribeRuntimeInvalidation(onRuntimeInvalidated)
			: undefined;
		setOwned({ ...identity, controller: lease.controller, routeAuthority });
		return () => {
			setOwned(undefined);
			unsubscribeRuntimeInvalidation?.();
			lease.release();
		};
	}, [
		agentId,
		onRuntimeInvalidated,
		profile.backendProfileId,
		profile.interactionSessionId,
		routeAuthority,
	]);

	const subscribe = useCallback(
		(listener: () => void) => controller?.subscribe(listener) ?? (() => {}),
		[controller],
	);
	const visible = useWorkspaceVisible();
	const getSnapshot = useMemo(() => {
		if (!controller) return () => DETACHED;
		const read = controller.getSettledSnapshot;
		return visible ? read : hiddenChatSnapshotReader(read);
	}, [controller, visible]);
	const liveText = useMemo<AgentChatLiveText>(
		() => ({
			subscribe,
			read: () => controller?.getSnapshot().page?.liveText ?? NO_LIVE_TEXT,
		}),
		[controller, subscribe],
	);
	const snapshot = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
	// What the queued prompt waits on, which the backend's activity tier
	// says and the conversation doesn't (#3475).
	const waitIn = (tiers: StructuredAgentRuntimeTiers) =>
		structuredAgentWait({ id: agentId, interactionProfile: profile }, tiers);
	const runtimeWait = useStore(
		useShallow((state) => waitIn(state.structuredAgentRuntimeTiers)),
	);

	// Surface the provider-reported conversation title to pane headers and the
	// Spaces navigator, which never subscribe to the conversation themselves.
	const page = "page" in snapshot ? snapshot.page : undefined;
	useEffect(() => {
		publishConversationTitle(agentId, observedConversationTitle(page));
	}, [agentId, page]);

	return {
		...snapshot,
		liveText,
		...(runtimeWait && { runtimeWait }),
		draftIdentity: {
			agentId,
			backendProfileId: profile.backendProfileId,
			interactionSessionId: profile.interactionSessionId,
		},
		putGoal: (update: AgentGoalUpdateV1) =>
			controller?.putGoal(update) ?? Promise.resolve(false),
		retryConnection: () => controller?.retryConnection(),
		loadOlder: () =>
			controller
				? controller.loadOlder()
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		readProviderHistory: (before: number, after = 0) =>
			controller
				? controller.readProviderHistory({ before, after })
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		readQueuedMessage: (clientMessageId: string) =>
			controller
				? controller.readQueuedMessage(clientMessageId)
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		dequeueMessage: (
			clientMessageId: string,
			restore?: (input: string) => boolean,
		) =>
			controller
				? controller.dequeueMessage(clientMessageId, restore)
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		loadMoreQueued: () =>
			controller
				? controller.loadMoreQueued()
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		send: (
			input: string,
			restore?: RestoreUnsentInput,
			editOf?: string,
		) =>
			controller
				? controller.send(input, restore, editOf)
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		queueMessage: (input: string) =>
			controller
				? controller.queueMessage(input)
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		resendFailedTurn: (goOn?: string) =>
			controller
				? controller.resendFailedTurn(goOn)
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		sendUnconfirmedAgain: (clientMessageId: string) =>
			controller
				? controller.sendUnconfirmedAgain(clientMessageId)
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		answerCloudQuestion: (itemId: string, message?: string) =>
			controller
				? controller.answerCloudQuestion(itemId, message)
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		retryTurn: (restore?: RestoreUnsentInput) =>
			controller
				? controller.retryTurn(restore)
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		editRetryableTurn: async (
			restore: RestoreRetainedInput,
			forExit?: string,
		) => controller?.editRetryableTurn(restore, forExit),
		answerPending: (requestId: string, answer: unknown) =>
			controller
				? controller.answerPending(requestId, answer)
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		interrupt: () =>
			controller
				? controller.interrupt()
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		resumeProvider: () =>
			controller
				? controller.resumeProvider(chatRuntimeWait(agentId, profile))
				: Promise.reject(new Error("agent_chat_controller_unavailable")),
		dismissActionError: () => controller?.dismissActionError(),
	};
}
