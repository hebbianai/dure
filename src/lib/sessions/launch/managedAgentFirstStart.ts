import { computeTextDigest } from "@/lib/agents/promptIdentity";
import { sameSshHostOperationalIdentity } from "@/lib/agents/resourceOperationalIdentity";
import { hmuxStructuredTerminalAttachError } from "@/lib/hmux/failure/structuredTerminalAttachFailure";
import {
	hmuxManagedGeneration,
	sameHmuxManagedGeneration,
} from "@/lib/hmux/identity/hmuxManagedGeneration";
import { resolveRemoteHmuxStandaloneController } from "@/lib/hmux/remote/remoteHmuxControllerResolution";
import { beginManagedRuntimeEnsure } from "@/lib/sessions/launch/managedRuntimeEnsure";
import { MANAGED_BOOTSTRAP_GEOMETRY } from "@/lib/sessions/managed/managedAgentRuntime";
import {
	ManagedSessionAbsentError,
	recordRemoteSessionEnd,
	stopManagedAgentProvider,
} from "@/lib/sessions/managed/managedAgentStop";
import { isClosedManagedSourceLineage } from "@/lib/sessions/managed/managedClosedLineageWake";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { sameManagedCreateSource } from "@/lib/sessions/managed/managedCreateSourceCas";
import { managedCreateSuccessorProjection } from "@/lib/sessions/managed/managedCreateSuccessorProjection";
import { errorMessage } from "@/lib/payloadGuards";
import {
	type PaneLocation,
	recoverPanesInTurn,
} from "@/lib/sessions/managed/recoverPanesInTurn";
import type { RemoteHmuxManagedPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import { resolvePaneById } from "@/lib/workspace/dock";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** True while the Agent's managed session has no committed create: a binding
 * takes its Host generation from the first create receipt, and one without it
 * names a session its pane can never attach to. The Agent and its worktree
 * were registered, then the start failed (the CLI missing, no credential on
 * the Host) or never ran, or the record predates managed sessions. Starting it
 * is safe either way: a create that did reach the Host is replayed by its
 * idempotent key. (Cleanup asks more of a never-created Agent, in
 * remoteNeverCreatedManagedAgentCleanup, because it deletes.) A local Agent
 * that already has its conversation, and no first command left to run, comes
 * back by the exact Resume, which needs no earlier session. */
export function managedAgentAwaitsFirstStart(agent: Agent): boolean {
	const binding = agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1" || binding.stopFence) return false;
	return (
		binding.source === "ssh" ||
		agent.pendingCmd !== undefined ||
		!managedConversationId(agent)
	);
}

/** Starts the Agent's never-created session the way Add Agent's Try again
 * does: the same Agent, create key and worktree, through its binding's own
 * adapter. Only a person's action calls this (Resume, Reconnect, Start fresh,
 * Fork), never a pane mount: a spawn
 * opens its pane before its own create, which carries the first prompt.
 * Resolves true once the create receipt is committed to the Agent's binding,
 * and false at once when there was nothing to start. */
export async function startManagedAgentFirstSession(
	agentId: string,
): Promise<boolean> {
	const agent = useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
	if (!agent || !managedAgentAwaitsFirstStart(agent)) return false;
	// The SSH create forks by the source's ID. A fork made before that was kept
	// has only its command, which the create doesn't read: it would start
	// another conversation in the fork's place (#4018).
	if (
		agent.runtimeBinding?.source === "ssh" &&
		agent.pendingCmd !== undefined &&
		!agent.forkedFromConversationId
	) {
		throw new Error(
			"remote_fork_source_unknown: this fork doesn't say which conversation it starts from; fork again",
		);
	}
	const operation = beginManagedRuntimeEnsure(
		agent,
		MANAGED_BOOTSTRAP_GEOMETRY,
	);
	try {
		await operation?.receipt;
	} catch (cause) {
		if (!isClosedManagedSourceLineage(cause) || !appKeepsRemoteSession(agent)) {
			throw cause;
		}
		// Nothing starts under a closed create again, but the Host closes it
		// before it stops what runs there. Finishing that stop first is what
		// keeps two sessions from one conversation.
		await stopManagedAgentProvider(agent).catch((stopCause: unknown) => {
			if (!(stopCause instanceof ManagedSessionAbsentError)) throw stopCause;
		});
		await takeNewRemoteSession(agentId, agent.sessionId, (current) => ({
			pendingCmd: current.pendingCmd,
		}));
		const renewed = useStore
			.getState()
			.agents.find((candidate) => candidate.id === agentId);
		if (!renewed) throw cause;
		// Another press started it while this one waited for the stop.
		if (!managedAgentAwaitsFirstStart(renewed)) return true;
		await beginManagedRuntimeEnsure(renewed, MANAGED_BOOTSTRAP_GEOMETRY)
			?.receipt;
	}
	return operation !== undefined;
}

/** Points an SSH Agent at a session of its own that no create has made yet, on
 * the same Host, folder and account. The new ID follows from the ended one's,
 * so presses in two windows ask the Host for one session, not two. Does nothing
 * once the Agent has another session than `sessionId`: a second press joins the
 * first one's start. */
async function takeNewRemoteSession(
	agentId: string,
	sessionId: string,
	carry: (current: Agent) => Partial<Agent>,
): Promise<string> {
	const digest = await computeTextDigest(`after\0${agentId}\0${sessionId}`);
	const next = `session_${digest.replace(/^sha256:/, "").slice(0, 32)}`;
	useStore.setState((state) => {
		const current = state.agents.find((candidate) => candidate.id === agentId);
		const binding = current?.runtimeBinding;
		if (
			!current ||
			current.sessionId !== sessionId ||
			binding?.runtime !== "hmux_managed_v1" ||
			binding.source !== "ssh"
		) {
			return {};
		}
		const {
			stopFence: _stopFence,
			initialPromptDigest: _initialPromptDigest,
			conversationIdentity: _conversationIdentity,
			...kept
		} = binding;
		const projection = managedCreateSuccessorProjection(state, current, {
			...kept,
			sessionId: next,
			createIdempotencyKey: next,
			commandBridgeNonce: `bridge_${next}`,
		});
		return {
			...projection,
			agents: projection.agents.map((agent) =>
				agent.id === agentId ? { ...agent, ...carry(current) } : agent,
			),
		};
	});
	return next;
}

/** An SSH Agent only this app keeps the session of. One a backend placed is
 * also in that backend's records: it would bring the ended session back over a
 * new one, and stop the ended one when the Agent is removed. */
export function appKeepsRemoteSession(agent: Agent): boolean {
	const binding = agent.runtimeBinding;
	return (
		binding?.runtime === "hmux_managed_v1" &&
		binding.source === "ssh" &&
		!binding.backendProfileId &&
		!agent.canonicalSpawn
	);
}

/** Whether Start fresh of an ended SSH Agent is this app's to do. One with a
 * conversation resumes it instead. */
export function remoteAgentStartsFreshHere(agent: Agent): boolean {
	return (
		appKeepsRemoteSession(agent) &&
		!managedConversationId(agent) &&
		!agent.conversationId?.trim()
	);
}

/** What the history of an ended SSH Agent can do, by who brings its session
 * back (`resumeEndedRemoteAgent`, `recoverExitedManagedConversationPane`): a
 * backend that placed it only goes on with the conversation it has, and one
 * with a conversation starts no new one. Undefined for any other Agent. */
export function endedRemoteAgentChoices(
	agent: Agent,
): { own: boolean; others: boolean; fresh: boolean } | undefined {
	const binding = agent.runtimeBinding;
	if (binding?.runtime !== "hmux_managed_v1" || binding.source !== "ssh") {
		return undefined;
	}
	const placed = binding.backendProfileId !== undefined;
	const others = appKeepsRemoteSession(agent);
	return {
		own: placed || others,
		others,
		fresh:
			managedAgentAwaitsFirstStart(agent) ||
			remoteAgentStartsFreshHere(agent) ||
			(placed && !managedConversationId(agent)),
	};
}

/** Runs a start while its pane shows it, and leaves a failure's cause there. */
async function startShownInPane(
	desktopId: string,
	panelId: string,
	start: () => Promise<boolean>,
): Promise<boolean> {
	let started = false;
	await recoverPanesInTurn(
		[{ desktopId, panelId }],
		"first_start",
		async (_pane, fail) => {
			try {
				started = await start();
				return started;
			} catch (error) {
				fail(error instanceof Error ? error.message : String(error), {
					sessionNeverStarted: true,
				});
				throw error;
			}
		},
	);
	return started;
}

/** Leaves why the first start of an Agent was refused on its pane in this window,
 * where the way on is offered. Starts nothing. */
export function leaveStartRefusalOnPane(
	pane: PaneLocation,
	refusal: unknown,
): void {
	void recoverPanesInTurn([pane], "first_start", async (_pane, fail) => {
		fail(errorMessage(refusal), { sessionNeverStarted: true });
		return false;
	});
}

/** Pin the launch inputs across pane lookup and the Host's exit check.
 * A replacement must never turn an exact retry into a fresh start. */
function guardRemoteStart(expected: Agent) {
	const hostId = expected.runtimeBinding?.hostId;
	const host = () => useStore.getState().sshHosts.find((item) => item.id === hostId);
	const original = host();
	return (current: Agent | undefined, successor?: { sessionId: string; conversationId?: string }) => {
		if (
			!current ||
			!appKeepsRemoteSession(current) ||
			(successor
				? current.sessionId !== successor.sessionId ||
					current.runtimeBinding?.hostId !== hostId ||
					current.provider !== expected.provider ||
					current.projectId !== expected.projectId ||
					current.worktreePath !== expected.worktreePath ||
					managedConversationId(current) !== successor.conversationId
				: !sameManagedCreateSource(current, expected)) ||
			(original && !sameSshHostOperationalIdentity(host(), original))
		) {
			throw new Error("client_agent_runtime_transition_conflict");
		}
	};
}

/** Starts the Agent's never-created session as its pane shows it, so that a
 * failure replaces what the last try left there. Work starts an Agent that may
 * have no pane here. */
export async function startAgentFirstSessionInPane(
	agentId: string,
	panelId: string,
): Promise<boolean> {
	const current = () => useStore.getState().agents.find((candidate) => candidate.id === agentId);
	const agent = current();
	const check = agent && appKeepsRemoteSession(agent) && managedConversationId(agent)
		? guardRemoteStart(agent)
		: undefined;
	const pane = await resolvePaneById(panelId).catch(() => undefined);
	const start = () => {
		check?.(current());
		return startManagedAgentFirstSession(agentId);
	};
	return pane ? startShownInPane(pane.desktopId, panelId, start) : start();
}

/** Starts an SSH Agent again after its session ended: fresh when it had no
 * conversation (#4032), else with `conversationId` (#4047). It gets a session
 * of its own, and the first start creates it: the ended one's create key can't
 * be used again, since Hmux continues a chain of sessions only from its first
 * create. Only the Host's word that the session ended counts, so none is left
 * running unseen. A session its listing leaves out is not known to have ended:
 * the listing skips a record it can't read, and doesn't say so. A start that
 * fails is one that never happened, which the pane offers again. */
export async function startEndedRemoteAgent(
	agentId: string,
	panelId: string,
	conversationId?: string,
): Promise<void> {
	const agent = useStore
		.getState()
		.agents.find((candidate) => candidate.id === agentId);
	const binding = agent?.runtimeBinding;
	if (
		!agent ||
		binding?.runtime !== "hmux_managed_v1" ||
		binding.source !== "ssh"
	) {
		throw new Error("agent is not bound to a remote managed Hmux runtime");
	}
	const check = guardRemoteStart(agent);
	await requireRemoteSessionEnded(agent, binding);
	const expected = await takeNewRemoteSession(agentId, binding.sessionId, (current) => {
		check(current);
		return conversationId ? { conversationId } : {};
	});
	// The pane turns to the new session here, and drops what it said of the
	// ended one: the start speaks through the pane's health from now on.
	const next = useStore.getState().agents.find((candidate) => candidate.id === agentId);
	check(next, { sessionId: expected, conversationId });
	await startAgentFirstSessionInPane(agentId, panelId);
}

/** Resolves once the Host itself says that this session ended. A session
 * whose Host process died, as in a reboot, stays listed as ready: the Host is
 * then asked to record its end, which it does only when the agent and every
 * process of its session are gone too. */
export async function requireRemoteSessionEnded(
	agent: Agent,
	binding: RemoteHmuxManagedPaneBindingV1,
): Promise<void> {
	const listed = await resolveRemoteHmuxStandaloneController(
		useStore.getState().sshHosts,
		binding,
	).catch((cause: unknown) => {
		if (
			hmuxStructuredTerminalAttachError(cause)?.code !== "hmux_session_exited"
		) {
			throw cause;
		}
	});
	if (!listed) return;
	const { session, target } = listed;
	const generation = hmuxManagedGeneration(session);
	// Only the Host's own "absent" counts, for the session this Agent ran. One
	// whose Host process lives would take the stop as its own and end the agent.
	if (
		session.hostLiveness !== "absent" ||
		!binding.stopFence ||
		!sameHmuxManagedGeneration(generation, binding.stopFence)
	) {
		throw new Error(SESSION_END_UNCONFIRMED);
	}
	await recordRemoteSessionEnd(binding, target, generation, {
		providerId: agent.provider,
		conversationId: managedConversationId(agent) ?? null,
	}).catch((cause: unknown) => {
		// The Host answers the same for an agent that still runs and for one it
		// can't tell about, so neither is said.
		throw /managed_stop_outcome_unknown\b/.test(
			cause instanceof Error ? cause.message : String(cause),
		)
			? new Error(SESSION_END_UNCONFIRMED)
			: cause;
	});
}

const SESSION_END_UNCONFIRMED = "managed_exited_conversation_recovery_required";
