/** The one chat-session registry for this window. The chat pane hook and
 * the CLI/HTTP input path acquire the same controller for an agent, so a
 * message sent from outside the pane lands in the same session the composer
 * uses (one authority, three transports). Outside the pane the lease is
 * held only for the send; the backend owns the turn from there. */

import type { AgentInputDelivery } from "../../../../cli/lib/contracts/agent-input-delivery.mjs";
import { AgentChatSessionController } from "@/lib/agents/chat/agentChatSessionController";
import { createAgentChatSessionRegistry } from "@/lib/agents/chat/agentChatSessionRegistry";
import type { AgentStructuredInteractionProfileV1 } from "@/lib/agents/chat/agentInteractionProfile";
import { publishConversationPlace } from "@/lib/agents/chat/conversationPresentationState";
import { observedConversationActivity } from "@/lib/agents/chat/observedRuntimeFacts";
import {
	createDureAgentConversationClient,
	type DureAgentConversationClient,
} from "@/lib/ipc/dureAgentConversation";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { useStore } from "@/store";

/** How far a running turn's activity time may trail its newest word. Rows
 * show the time in minutes; a turn's end is told exactly. */
const RUNNING_ACTIVITY_STEP_MS = 15_000;

const clients = new Map<
	string,
	ReturnType<typeof createDureAgentConversationClient>
>();
let fixtureClient: DureAgentConversationClient | undefined;

/** Development-only native QA: every Chat surface in this window reads and
 * writes this fixture conversation instead of a backend. Only an explicit
 * `qaChatLargeWindow` page may install one. */
export function serveAgentChatFixtureForQa(
	client: DureAgentConversationClient,
): void {
	if (
		!import.meta.env.DEV ||
		!new URLSearchParams(location.search).has("qaChatLargeWindow")
	)
		throw new Error("A fixture conversation requires explicit development QA");
	fixtureClient = client;
}

function clientForProfile(backendProfileId: string) {
	if (fixtureClient) return fixtureClient;
	let client = clients.get(backendProfileId);
	if (!client) {
		client = createDureAgentConversationClient({ profileId: backendProfileId });
		clients.set(backendProfileId, client);
	}
	return client;
}

const registry = createAgentChatSessionRegistry({
	create: ({
		agentId,
		backendProfileId,
		interactionSessionId,
		routeAuthority,
	}) => {
		const controller = new AgentChatSessionController({
			agentId,
			interactionSessionId,
			client: routeAuthority
				? createDureAgentConversationClient({
						profileId: backendProfileId,
						routeAuthority,
					})
				: clientForProfile(backendProfileId),
		});
		// One observer per shared controller, including CLI-originated turns.
		// It projects presentation into the existing session activity store.
		controller.subscribe(() => {
			const page = controller.getSnapshot().page;
			if (!page) return;
			const state = useStore.getState();
			const agent = state.agents.find((candidate) => candidate.id === agentId);
			const profile = agent?.interactionProfile;
			if (
				!agent ||
				profile?.kind !== "structured_protocol" ||
				profile.backendProfileId !== backendProfileId ||
				profile.interactionSessionId !== page.binding.interactionSessionId
			) {
				return;
			}
			publishConversationPlace(
				agent.id,
				page.place?.kind === "cloud" ? "cloud" : undefined,
			);
			const activity = observedConversationActivity(page);
			state.setSessionActivity(
				agent.sessionId,
				activity.text,
				activity.at,
				page.activeTurn ? RUNNING_ACTIVITY_STEP_MS : 0,
			);
		});
		return controller;
	},
});

export function acquireAgentChatSession(input: {
	routeAuthority?: DureBackendRouteAuthorityV1;
	agentId: string;
	backendProfileId: string;
	interactionSessionId: string;
}) {
	return registry.acquire(input);
}

const READY_TIMEOUT_MS = 15_000;

function waitForReady(
	controller: AgentChatSessionController,
	timeoutMs: number,
): Promise<void> {
	return new Promise((resolve, reject) => {
		const settle = (): boolean => {
			const snapshot = controller.getSnapshot();
			if (snapshot.phase === "ready") {
				resolve();
				return true;
			}
			if (snapshot.phase === "error") {
				reject(new Error(snapshot.error ?? "agent_chat_session_error"));
				return true;
			}
			return false;
		};
		if (settle()) return;
		const timer = setTimeout(() => {
			unsubscribe();
			reject(new Error("agent_chat_session_not_ready"));
		}, timeoutMs);
		const unsubscribe = controller.subscribe(() => {
			if (settle()) {
				clearTimeout(timer);
				unsubscribe();
			}
		});
	});
}

/** Sends a message into the agent's chat session for a sender that keeps
 * its own text, such as `dure send`: a fresh turn when idle, the running turn
 * otherwise, and the queue when a turn started or ended under the send. The
 * caller gets where it landed or why it did not; nothing is retained for the
 * composer's Retry or Edit. */
export async function sendAgentChatMessage({
	agentId,
	profile,
	text,
}: {
	agentId: string;
	profile: AgentStructuredInteractionProfileV1;
	text: string;
}): Promise<{ delivery: AgentInputDelivery }> {
	const lease = registry.acquire({
		agentId,
		backendProfileId: profile.backendProfileId,
		interactionSessionId: profile.interactionSessionId,
	});
	try {
		const { controller } = lease;
		await waitForReady(controller, READY_TIMEOUT_MS);
		return { delivery: await controller.deliverFromSender(text) };
	} finally {
		lease.release();
	}
}
