import { agentBackendProfileId, agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { waitsForPerson } from "@/lib/agents/needsPerson";
import { buildQuickDispatchPrompt, quickDispatchPromptByteLength } from "@/lib/agents/quickDispatch/quickDispatchPrompt";
import { saveSessionFiles } from "@/lib/files/sessionFileTransfer";
import {
	agentInputNotWritten,
	MAX_MANAGED_AGENT_INPUT_BYTES,
	sendHmuxAgentCommandInput,
} from "@/lib/sessions/managed/managedAgentInput";
import type { TeamDraftFile } from "@/lib/team/teamModel";
import { sameRemoteManagedBinding } from "@/lib/terminal/managedBindingEquality";
import { isRemoteHmuxPaneBinding, type RemoteHmuxManagedPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import type { WriteFirstOutcome } from "@/lib/work/writeFirst";
import { useStore } from "@/store";
import type { Agent } from "@/types";

type TerminalAgent = Agent & { runtimeBinding: RemoteHmuxManagedPaneBindingV1 };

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

function terminalRefusal(agent: TerminalAgent, text: string): WriteFirstOutcome | undefined {
	const state = useAgentAttention.getState().displayStates[agent.id] ?? useStore.getState().agentActivity[agent.id];
	if (state === "exited") return { taken: false, notice: { reason: "terminal.ended" } };
	// Enter could answer a question or approve a request in the terminal, or
	// choose in the menu shown at a usage limit or a sign-in. A failed turn
	// leaves the prompt free for the next message.
	if (waitsForPerson(state) && state !== "error")
		return { taken: false, notice: { reason: state === "blocked" || state === "input" ? "terminal.attention_pending" : "terminal.refused" } };
	// Submitting the message adds one byte for Enter.
	if (quickDispatchPromptByteLength(text) + 1 > MAX_MANAGED_AGENT_INPUT_BYTES)
		return { taken: false, notice: { reason: "terminal.too_long" } };
}

export async function writeWorkTerminal(
	agent: TerminalAgent,
	body: string,
	files: readonly TeamDraftFile[],
): Promise<WriteFirstOutcome> {
	let text = body;
	if (files.length) {
		const beforeUpload = terminalRefusal(agent, body.trim());
		if (beforeUpload) return beforeUpload;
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
		const current = currentWorkTerminal({ profile: agentBackendProfileId(agent), agentId: agent.id });
		if (!sameRemoteManagedBinding(current?.runtimeBinding, agent.runtimeBinding))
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
		const reason = code === "hmux_input_draft_pending" ? "terminal.draft"
			: code === "pane_changed" ? "terminal.changed" : "terminal.refused";
		return { taken: false, notice: { reason } };
	}
	useAgentAttention.getState().armCompletion(agent.sessionId);
	return { taken: true };
}
