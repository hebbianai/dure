import { agentBackendProfileId, agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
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
export function writesToWorkTerminal(agent: Agent | undefined, ended: boolean): agent is TerminalAgent {
	return !!agent && !ended && isRemoteHmuxPaneBinding(agent.runtimeBinding) &&
		agentManagerBackendProfileId(agent) === undefined;
}

/** The Work row as it stands when either window asks to send its draft. */
export function currentWorkTerminal({ profile, agentId }: { profile: string; agentId: string }) {
	const { agents, agentActivity } = useStore.getState();
	const agent = agents.find((item) => item.id === agentId && agentBackendProfileId(item) === profile);
	const state = useAgentAttention.getState().displayStates[agentId] ?? agentActivity[agentId];
	return writesToWorkTerminal(agent, state === "exited") ? agent : undefined;
}

const TOO_LONG: WriteFirstOutcome = { taken: false, notice: { reason: "terminal.too_long" } };

function exceedsTerminalLimit(text: string) {
	// Submitting the message adds one byte for Enter.
	return quickDispatchPromptByteLength(text) + 1 > MAX_MANAGED_AGENT_INPUT_BYTES;
}

export async function writeWorkTerminal(
	agent: TerminalAgent,
	body: string,
	files: readonly TeamDraftFile[],
): Promise<WriteFirstOutcome> {
	// Skip the upload if the text alone cannot fit. Only the server knows the final paths.
	let text = files.length ? body.trim() : body;
	if (exceedsTerminalLimit(text)) return TOO_LONG;
	if (files.length) {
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
		if (exceedsTerminalLimit(text)) return TOO_LONG;
		// A replacement session must never receive the previous one's files.
		const current = currentWorkTerminal({ profile: agentBackendProfileId(agent), agentId: agent.id });
		if (!sameRemoteManagedBinding(current?.runtimeBinding, agent.runtimeBinding))
			return { taken: false, notice: { reason: "terminal.changed" } };
	}
	try {
		await sendHmuxAgentCommandInput(agent, text, true);
		return { taken: true };
	} catch (error) {
		if (!agentInputNotWritten(error)) return { taken: false, notice: { reason: "terminal.unconfirmed" } };
		const code = error instanceof Error && "code" in error ? error.code : undefined;
		const reason = code === "hmux_input_draft_pending" ? "terminal.draft"
			: code === "pane_changed" ? "terminal.changed" : "terminal.refused";
		return { taken: false, notice: { reason } };
	}
}
