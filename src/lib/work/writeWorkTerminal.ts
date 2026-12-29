import { agentBackendProfileId, agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { buildQuickDispatchPrompt, quickDispatchPromptByteLength } from "@/lib/agents/quickDispatch/quickDispatchPrompt";
import { sameSshHostOperationalIdentity } from "@/lib/agents/resourceOperationalIdentity";
import { serverStartFailure } from "@/lib/agents/serverStartFailure";
import { saveSessionFiles } from "@/lib/files/sessionFileTransfer";
import { hmuxStructuredTerminalAttachError } from "@/lib/hmux/failure/structuredTerminalAttachFailure";
import { safeOpaqueId } from "@/lib/payloadGuards";
import { appKeepsRemoteSession, remoteAgentStartsFreshHere } from "@/lib/sessions/launch/managedAgentFirstStart";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { sameManagedCreateSource } from "@/lib/sessions/managed/managedCreateSourceCas";
import {
	agentInputNotWritten,
	MAX_MANAGED_AGENT_INPUT_BYTES,
	sendHmuxAgentCommandInput,
	sendHmuxInitialAgentPrompt,
} from "@/lib/sessions/managed/managedAgentInput";
import { ManagedAgentInputError } from "@/lib/sessions/managed/managedAgentInputError";
import type { TeamDraftFile, TeamNotice } from "@/lib/team/teamModel";
import { sameRemoteManagedBinding } from "@/lib/terminal/managedBindingEquality";
import { terminalRecoveryFailure } from "@/lib/terminal/terminalRecoveryFailure";
import { isRemoteHmuxPaneBinding, type RemoteHmuxManagedPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import type { WriteFirstOutcome } from "@/lib/work/writeFirst";
import { useStore } from "@/store";
import type { Agent } from "@/types";

export type TerminalAgent = Agent & { runtimeBinding: RemoteHmuxManagedPaneBindingV1 };

/** A backend's binding still names it while its connection is down. Only
 * the app's own SSH sessions take Work messages through their terminal. */
export function writesToWorkTerminal(agent: Agent | undefined): agent is TerminalAgent {
	return !!agent && isRemoteHmuxPaneBinding(agent.runtimeBinding) &&
		agentManagerBackendProfileId(agent) === undefined;
}

/** The Work row as it stands when either window asks to send its draft. */
export function currentWorkTerminal({ profile, agentId }: { profile: string; agentId: string }) {
	const agent = useStore.getState().agents.find((item) => item.id === agentId && agentBackendProfileId(item) === profile);
	return writesToWorkTerminal(agent) ? agent : undefined;
}

function displayState({ id }: TerminalAgent) {
	return useAgentAttention.getState().displayStates[id] ?? useStore.getState().agentActivity[id];
}

function currentAgent(agent: TerminalAgent) {
	return currentWorkTerminal({ profile: agentBackendProfileId(agent), agentId: agent.id });
}

function currentHost(agent: TerminalAgent) {
	return useStore.getState().sshHosts.find(({ id }) => id === agent.runtimeBinding.hostId);
}

/** A failed create leaves the exact conversation on a pending binding. A
 * retry joins that create even if its activity still reads connecting. */
function needsResume(agent: TerminalAgent) {
	return displayState(agent) === "exited" ||
		(!agent.runtimeBinding.stopFence && agent.started && !!managedConversationId(agent));
}

/** Only an explicit Start fresh can replace an empty terminal from Spaces.
 * Never replace an accepted first prompt whose identity was not observed. */
export function workStartsFresh(agent: Agent | undefined) {
	return writesToWorkTerminal(agent) && !!agent.runtimeBinding.stopFence &&
		!agent.runtimeBinding.initialPromptDigest && remoteAgentStartsFreshHere(agent);
}

function routeNotice(message: string): TeamNotice | undefined {
	if (message === "remote_hmux_host_not_registered") return { reason: "terminal.host" };
	if (message === "managed_exited_conversation_recovery_required" || message === "remote_hmux_session_not_found")
		return { reason: "terminal.end_unconfirmed" };
	if (message === "client_agent_runtime_transition_conflict") return { reason: "terminal.changed" };
	if (/^(?:hmux_ssh_(?:unreachable|timed_out|route_unavailable|route_unclear|jump_host_failed)\b|ssh:)/i.test(message))
		return { reason: "terminal.unreachable" };
}

function resumeFailure(cause: unknown): TeamNotice {
	const failure = terminalRecoveryFailure("resume", cause);
	if (failure.busy) return { reason: "terminal.busy" };
	if (failure.heldElsewhere) return { reason: "terminal.held" };
	if (cause && typeof cause === "object" && "reason" in cause) {
		if (cause.reason === "cwd_unavailable") return { reason: "terminal.folder" };
		if (cause.reason === "executable_not_found") return { reason: "terminal.resume_failed", startDetail: failure.detail };
	}
	return routeNotice(hmuxStructuredTerminalAttachError(cause)?.code ?? failure.detail) ??
		{ reason: "terminal.resume_failed", startDetail: serverStartFailure(cause) };
}

/** Only the Host can confirm the exit and commit the next generation.
 * Never give the launch a draft: Work submits it once, after that receipt. */
async function resumeWorkTerminal(
	agent: TerminalAgent,
	fresh: boolean,
	panelId?: string,
): Promise<TerminalAgent | TeamNotice> {
	const { resumeEndedAgent } = await import("@/lib/sessions/managed/resumeEndedAgent");
	const { runtimeBinding: binding } = agent;
	const conversation = managedConversationId(agent);
	if (!fresh && !safeOpaqueId(conversation)) return { reason: "terminal.conversation_unknown" };
	const state = useStore.getState();
	const host = currentHost(agent);
	if (!host) return { reason: "terminal.host" };
	const project = state.projects.find(({ id }) => id === agent.projectId);
	if (!agent.worktreePath?.trim() || project?.kind !== "ssh" || project.sshHostId !== host.id)
		return { reason: "terminal.folder" };
	if (!appKeepsRemoteSession(agent) || agent.pendingCmd !== undefined ||
		binding.sessionId !== agent.sessionId || !sameManagedCreateSource(currentAgent(agent), agent) ||
		state.agents.filter(({ id }) => id === agent.id).length !== 1)
		return { reason: "terminal.changed" };
	await resumeEndedAgent(agent, panelId);
	const next = currentAgent(agent);
	if (!next?.runtimeBinding.stopFence || !appKeepsRemoteSession(next) ||
		(binding.stopFence && next.sessionId === agent.sessionId) ||
		next.runtimeBinding.sessionId !== next.sessionId || next.runtimeBinding.hostId !== host.id ||
		next.runtimeBinding.workspaceId !== binding.workspaceId || next.projectId !== agent.projectId ||
		next.worktreePath !== agent.worktreePath || next.provider !== agent.provider ||
		(!fresh && managedConversationId(next) !== conversation) ||
		!sameSshHostOperationalIdentity(currentHost(next), host))
		return { reason: "terminal.changed" };
	return next;
}

function terminalRefusal(agent: TerminalAgent, text: string): WriteFirstOutcome | undefined {
	const state = displayState(agent);
	if (state === "exited") return refused("terminal.ended");
	// Enter could answer a question or approve a request in the terminal. A
	// failed turn or a usage limit may leave the prompt free: there the Host
	// refuses the write only while a menu holds the keys.
	if (state === "blocked" || state === "input")
		return refused("terminal.attention_pending");
	// Submitting the message adds one byte for Enter.
	if (quickDispatchPromptByteLength(text) + 1 > MAX_MANAGED_AGENT_INPUT_BYTES)
		return refused("terminal.too_long");
}

export interface ResumeAction {
	panelId?: string;
	fresh: boolean;
}

/** A session can be live even if the message never reached it. A bare
 * Resume has no message outcome. The original cause belongs to recovery. */
export interface TerminalWrite {
	resumed?: true;
	outcome?: WriteFirstOutcome;
	cause?: unknown;
}

function refused(reason: string): WriteFirstOutcome {
	return { taken: false, notice: { reason } };
}

type Delivery = "running" | "fresh" | "resume";

/** Only a catalog-confirmed exit before command dispatch returns undefined.
 * Nothing after dispatch, including a lost reply, can trigger a second write. */
async function submit(agent: TerminalAgent, text: string, delivery: Delivery): Promise<WriteFirstOutcome | undefined> {
	const refusal = terminalRefusal(agent, text);
	if (refusal) return refusal;
	try {
		if (delivery === "resume") {
			const conversationId = managedConversationId(agent);
			if (!conversationId) return refused("terminal.conversation_unknown");
			await sendHmuxInitialAgentPrompt(agent, text, { providerId: agent.provider, conversationId });
		} else if (delivery === "fresh") await sendHmuxInitialAgentPrompt(agent, text);
		else await sendHmuxAgentCommandInput(agent, text, true, 0);
	} catch (error) {
		if (!agentInputNotWritten(error)) return refused("terminal.unconfirmed");
		if (error instanceof ManagedAgentInputError && error.beforeDispatch) {
			if (delivery === "running" && error.code === "hmux_session_exited") return undefined;
			const notice = routeNotice(error.code) ?? routeNotice(error.message);
			if (notice) return { taken: false, notice };
		}
		const code = error instanceof Error && "code" in error ? error.code : undefined;
		if (code === "pane_changed") return refused("terminal.changed");
		if (delivery === "running" && code === "hmux_input_draft_pending") {
			const state = displayState(agent);
			return refused(state === "limit" || state === "signedOut" ? "terminal.menu" : "terminal.draft");
		}
		return refused("terminal.refused");
	}
	useAgentAttention.getState().armCompletion(agent.sessionId);
	return { taken: true };
}

export async function writeWorkTerminal(
	agent: TerminalAgent,
	body: string,
	files: readonly TeamDraftFile[],
	action?: ResumeAction,
): Promise<TerminalWrite> {
	const uploads = files.flatMap(({ fileName, dataB64 }) =>
		dataB64 === undefined ? [] : [{ fileName, dataB64 }],
	);
	if (uploads.length !== files.length) return { outcome: refused("unknown_attachment") };
	// The final check also counts remote paths and the submit byte.
	if (quickDispatchPromptByteLength(files.length ? body.trim() : body) + 1 > MAX_MANAGED_AGENT_INPUT_BYTES)
		return { outcome: refused("terminal.too_long") };

	const host = currentHost(agent);
	let text = body;
	let uploaded = false;
	const deliver = async (target: TerminalAgent, delivery: Delivery) => {
		if (uploads.length && !uploaded) {
			const beforeUpload = terminalRefusal(target, body.trim());
			if (beforeUpload) return beforeUpload;
			try {
				const paths = await saveSessionFiles(target.runtimeBinding.hostId, uploads);
				text = buildQuickDispatchPrompt(body, paths);
				uploaded = true;
			} catch {
				return refused("hosting.upload_lost");
			}
			const current = currentAgent(target);
			if (!current || !sameRemoteManagedBinding(current.runtimeBinding, target.runtimeBinding) ||
				(host && !sameSshHostOperationalIdentity(currentHost(current), host)) ||
				(managedConversationId(target) && managedConversationId(current) !== managedConversationId(target)))
				return refused("terminal.changed");
		}
		return submit(target, text, delivery);
	};

	if (!action && !needsResume(agent)) {
		const outcome = await deliver(agent, "running");
		if (outcome) return { outcome };
		// The catalog saw exit before the app did. Reuse files only on the
		// very same server and recheck the session before attempting Resume.
		if (!sameSshHostOperationalIdentity(currentHost(agent), host))
			return { outcome: refused("terminal.changed") };
	}

	const fresh = !!action?.fresh && workStartsFresh(agent);
	let next: TerminalAgent | TeamNotice;
	try {
		next = await resumeWorkTerminal(agent, fresh, action?.panelId);
	} catch (cause) {
		return { outcome: { taken: false, notice: resumeFailure(cause) }, cause };
	}
	if ("reason" in next) return { outcome: { taken: false, notice: next } };
	if (!body.trim() && !files.length) return { resumed: true };
	return { resumed: true, outcome: await deliver(next, fresh ? "fresh" : "resume") };
}
