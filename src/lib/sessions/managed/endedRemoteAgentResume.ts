import { agentRuntimeRepair } from "@/lib/agents/agentRuntimeRepair";
import {
	followCommittedRuntime,
	startStoppedAgentRuntime,
} from "@/lib/agents/agentRuntimeStart";
import { assertShowableWithoutProject } from "@/lib/agents/agentRuntimeTransitionTarget";
import { createDureAgentRuntimeClient } from "@/lib/ipc/dureAgentRuntime";
import { dureBackendRefused } from "@/lib/ipc/dureBackend";
import { wakeClosedManagedLineage } from "@/lib/sessions/managed/managedClosedLineageWake";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { useStore } from "@/store";

/** Resumes `conversationId` for an SSH Agent whose session ended, on the same
 * Host, folder and account (#4047). A backend that placed the Agent brings it
 * back, so that its records and the pane name one session; any other gets a
 * session of its own from here. Resolves false, and does nothing, for any
 * other Agent. */
export async function resumeEndedRemoteAgent(
	agentId: string,
	panelId: string,
	conversationId: string,
): Promise<boolean> {
	const agent = useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
	const binding = agent?.runtimeBinding;
	const exact = conversationId.trim();
	if (
		!agent ||
		!exact ||
		binding?.runtime !== "hmux_managed_v1" ||
		binding.source !== "ssh"
	) {
		return false;
	}
	const {
		appKeepsRemoteSession,
		requireRemoteSessionEnded,
		startEndedRemoteAgent,
	} = await import("@/lib/sessions/launch/managedAgentFirstStart");
	if (binding.backendProfileId) {
		// A backend brings back the conversation it holds for the Agent, and
		// would do so in place of another one chosen from the history.
		if (managedConversationId(agent) !== exact) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
		// Hibernate, which ends what a wake replaces, never asks whether the
		// session still runs, so the Host is asked first.
		await requireRemoteSessionEnded(agent, binding);
		return startThroughBackend(
			agentId,
			binding.backendProfileId,
			binding.sessionId,
			exact,
		);
	}
	if (!appKeepsRemoteSession(agent)) return false;
	await startEndedRemoteAgent(agentId, panelId, exact);
	return true;
}

/** Start fresh of an SSH Agent that a backend placed and whose session ended
 * without a conversation (#4047). It goes through that backend, as Resume
 * does. Resolves false, and does nothing, for any other Agent. */
export async function startEndedRemoteAgentFresh(
	agentId: string,
): Promise<boolean> {
	const agent = useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
	const binding = agent?.runtimeBinding;
	if (
		!agent ||
		binding?.runtime !== "hmux_managed_v1" ||
		binding.source !== "ssh" ||
		!binding.backendProfileId ||
		managedConversationId(agent)
	) {
		return false;
	}
	const { requireRemoteSessionEnded } = await import(
		"@/lib/sessions/launch/managedAgentFirstStart"
	);
	await requireRemoteSessionEnded(agent, binding);
	return startThroughBackend(
		agentId,
		binding.backendProfileId,
		binding.sessionId,
		null,
	);
}

/** `conversationId` is null for a new conversation. */
async function startThroughBackend(
	agentId: string,
	backendProfileId: string,
	endedSessionId: string,
	conversationId: string | null,
): Promise<boolean> {
	try {
		return (
			(await startStoppedAgentRuntime(agentId, backendProfileId)) ||
			(await wakeClosedManagedLineage(
				agentId,
				conversationId,
				endedSessionId,
			)) !== undefined
		);
	} catch (cause) {
		const now = await createDureAgentRuntimeClient({
			profileId: backendProfileId,
		})
			.inspect(agentId)
			.catch(() => undefined);
		// Another window's Resume can get there between this one's steps.
		if (
			now?.state === "stable" &&
			now.interactionProfile === "native_cli" &&
			now.sessionId !== endedSessionId &&
			(conversationId === null ||
				now.providerConversationRef === conversationId)
		) {
			// One this window can't show is no Resume here: the pane would stay
			// on the ended session without a word.
			assertShowableWithoutProject(agentId, now, backendProfileId);
			followCommittedRuntime(agentId, now, backendProfileId);
			return true;
		}
		// The backend answers a start that failed with only that a repair is
		// due, and keeps why with the change it parked.
		const parked = now && agentRuntimeRepair(now);
		if (parked && dureBackendRefused(cause, "agent_runtime_repair_required")) {
			throw new Error(parked.providerCode);
		}
		throw cause;
	}
}
