import { agentBackendProfileId, agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { buildQuickDispatchPrompt, quickDispatchPromptByteLength } from "@/lib/agents/quickDispatch/quickDispatchPrompt";
import { sameSshHostOperationalIdentity } from "@/lib/agents/resourceOperationalIdentity";
import { saveSessionFiles } from "@/lib/files/sessionFileTransfer";
import { hmuxStructuredTerminalAttachError } from "@/lib/hmux/failure/structuredTerminalAttachFailure";
import { safeOpaqueId } from "@/lib/payloadGuards";
import { appKeepsRemoteSession } from "@/lib/sessions/launch/managedAgentFirstStart";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { sameManagedCreateSource } from "@/lib/sessions/managed/managedCreateSourceCas";
import { resumeEndedAgent } from "@/lib/sessions/managed/resumeEndedAgent";
import {
	agentInputNotWritten,
	MAX_MANAGED_AGENT_INPUT_BYTES,
	sendHmuxAgentCommandInput,
} from "@/lib/sessions/managed/managedAgentInput";
import type { TeamDraftFile, TeamNotice } from "@/lib/team/teamModel";
import { sameRemoteManagedBinding } from "@/lib/terminal/managedBindingEquality";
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

function resumeFailure(cause: unknown): TeamNotice {
	const message = hmuxStructuredTerminalAttachError(cause)?.code ??
		(cause instanceof Error ? cause.message : String(cause));
	if (message === "managed_exited_conversation_recovery_required" || message === "remote_hmux_session_not_found")
		return { reason: "terminal.end_unconfirmed" };
	if (message === "client_agent_runtime_transition_conflict") return { reason: "terminal.changed" };
	if (cause && typeof cause === "object" && "reason" in cause && cause.reason === "cwd_unavailable")
		return { reason: "terminal.folder" };
	if (/^(?:hmux_ssh_(?:unreachable|timed_out|route_unavailable|route_unclear|jump_host_failed)\b|ssh:)/i.test(message))
		return { reason: "terminal.unreachable" };
	return { reason: "terminal.resume_failed" };
}

/** Only the Host can confirm the exit and commit the next generation.
 * Never give the launch a draft: Work submits it once, after that receipt. */
export async function resumeWorkTerminal(
	agent: TerminalAgent,
	panelId?: string,
): Promise<TerminalAgent | TeamNotice> {
	const { runtimeBinding: binding } = agent;
	const conversation = managedConversationId(agent);
	if (!safeOpaqueId(conversation)) return { reason: "terminal.conversation_unknown" };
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
	try {
		await resumeEndedAgent(agent, panelId);
	} catch (cause) {
		return resumeFailure(cause);
	}
	const next = currentAgent(agent);
	if (!next?.runtimeBinding.stopFence || !appKeepsRemoteSession(next) ||
		(binding.stopFence && next.sessionId === agent.sessionId) ||
		next.runtimeBinding.sessionId !== next.sessionId || next.runtimeBinding.hostId !== host.id ||
		next.runtimeBinding.workspaceId !== binding.workspaceId || next.projectId !== agent.projectId ||
		next.worktreePath !== agent.worktreePath || next.provider !== agent.provider ||
		managedConversationId(next) !== conversation ||
		!sameSshHostOperationalIdentity(currentHost(next), host))
		return { reason: "terminal.changed" };
	return next;
}

function terminalRefusal(agent: TerminalAgent, text: string): WriteFirstOutcome | undefined {
	const state = displayState(agent);
	if (state === "exited") return { taken: false, notice: { reason: "terminal.ended" } };
	// Enter could answer a question or approve a request in the terminal. A
	// failed turn or a usage limit may leave the prompt free: there the Host
	// refuses the write only while a menu holds the keys.
	if (state === "blocked" || state === "input")
		return { taken: false, notice: { reason: "terminal.attention_pending" } };
	// Submitting the message adds one byte for Enter.
	if (quickDispatchPromptByteLength(text) + 1 > MAX_MANAGED_AGENT_INPUT_BYTES)
		return { taken: false, notice: { reason: "terminal.too_long" } };
}

export async function writeWorkTerminal(
	agent: TerminalAgent,
	body: string,
	files: readonly TeamDraftFile[],
	resume?: { panelId?: string },
): Promise<WriteFirstOutcome> {
	if (resume || needsResume(agent)) {
		const next = await resumeWorkTerminal(agent, resume?.panelId);
		if ("reason" in next) return { taken: false, notice: next };
		agent = next;
	}
	let text = body;
	if (files.length) {
		const beforeUpload = terminalRefusal(agent, body.trim());
		if (beforeUpload) return beforeUpload;
		const host = currentHost(agent);
		const uploads = files.flatMap(({ fileName, dataB64 }) =>
			dataB64 === undefined ? [] : [{ fileName, dataB64 }],
		);
		if (uploads.length !== files.length) return { taken: false, notice: { reason: "unknown_attachment" } };
		try {
			const paths = await saveSessionFiles(agent.runtimeBinding.hostId, uploads);
			text = buildQuickDispatchPrompt(body, paths);
		} catch {
			return { taken: false, notice: { reason: "hosting.upload_lost" } };
		}
		// A replacement session must never receive the previous one's files.
		const current = currentAgent(agent);
		if (!current || !sameRemoteManagedBinding(current.runtimeBinding, agent.runtimeBinding) ||
			(host && !sameSshHostOperationalIdentity(currentHost(current), host)) ||
			(managedConversationId(agent) && managedConversationId(current) !== managedConversationId(agent)))
			return { taken: false, notice: { reason: "terminal.changed" } };
	}
	// The agent may have asked a question while the server prepared the paths.
	const refusal = terminalRefusal(agent, text);
	if (refusal) return refusal;
	try {
		await sendHmuxAgentCommandInput(agent, text, true, 0);
	} catch (error) {
		if (!agentInputNotWritten(error)) return { taken: false, notice: { reason: "terminal.unconfirmed" } };
		const code = error instanceof Error && "code" in error ? error.code : undefined;
		// The Host gives one code for the person's unsent text and for an open menu.
		const state = displayState(agent);
		const reason = code === "hmux_input_draft_pending"
			? (state === "limit" || state === "signedOut" ? "terminal.menu" : "terminal.draft")
			: code === "pane_changed" ? "terminal.changed" : "terminal.refused";
		return { taken: false, notice: { reason } };
	}
	useAgentAttention.getState().armCompletion(agent.sessionId);
	return { taken: true };
}
