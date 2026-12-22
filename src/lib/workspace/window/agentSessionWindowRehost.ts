import {
	type NativeAgentRehostCommand,
	type NativeAgentRehostPresentationV1,
	type NativeAgentRehostSurface,
	parseNativeAgentRehostCommand,
	parseNativeAgentRehostPresentation,
} from "@/lib/agents/agentRehostSurface";
import {
	type AgentSessionPaneChannelBackend,
	type AgentSessionPaneChannelCommand,
	type AgentSessionPaneChannelMirror,
	type AgentSessionPaneChannelPublication,
	type AgentSessionPaneChannelResult,
	createAgentSessionPaneChannel,
} from "./agentSessionWindowPaneChannel";

/** The pre-update Host rehost strip's steps, sent by a large window to the
 * window that owns its source pane. `watch` asks for the pane's rehost state
 * now and on every change until `unwatch`; `run` hands the agent to the
 * source window's Update agents run. */
export type AgentSessionRehostCommand = AgentSessionPaneChannelCommand<
	"agent_rehost",
	NativeAgentRehostCommand
>;

export type AgentSessionRehostResult = AgentSessionPaneChannelResult<
	"agent_rehost",
	NativeAgentRehostPresentationV1
>;

export type AgentSessionRehostBackend = AgentSessionPaneChannelBackend;
export type AgentSessionRehostPublication =
	AgentSessionPaneChannelPublication<NativeAgentRehostSurface>;
export type AgentSessionRehostMirror = AgentSessionPaneChannelMirror<
	NativeAgentRehostPresentationV1,
	NativeAgentRehostCommand,
	void
>;

const channel = createAgentSessionPaneChannel<
	"agent_rehost",
	NativeAgentRehostPresentationV1,
	NativeAgentRehostCommand
>({
	action: "agent_rehost",
	event: "dure://agent-session/agent-rehost",
	parsePresentation: parseNativeAgentRehostPresentation,
	parseCommand: parseNativeAgentRehostCommand,
	unavailableCode: "client_agent_rehost_unavailable",
	invalidCommand: "The agent rehost command is invalid.",
	receiptInvalid:
		"The agent rehost receipt is invalid; the outcome is uncertain.",
});

export const agentSessionRehostStepValid = channel.stepValid;
export const agentSessionRehostStep = channel.step;
export const executeAgentSessionRehostStep = channel.execute;

/** Publishes a pane's rehost strip to the large window that shows the pane. */
export function publishAgentSessionRehost(
	paneId: string,
	initial: NativeAgentRehostSurface,
	transport?: AgentSessionRehostBackend,
): AgentSessionRehostPublication {
	return channel.publish(paneId, initial, transport);
}

/** A large window's view of its source pane's rehost strip. */
export function agentSessionRehostMirror(
	source: { sourceWindowLabel: string; paneId: string },
	send: (
		command: AgentSessionRehostCommand,
	) => Promise<{ readonly kind: string }>,
	transport?: AgentSessionRehostBackend,
): AgentSessionRehostMirror {
	return channel.mirror(source, send, transport);
}
