import { isBackendReleaseVersion } from "@/lib/ipc/dureBackendRelease";
import { boundedNonEmptyString, isRecord } from "@/lib/payloadGuards";
import {
	type AgentSessionPaneChannelCommand,
	type AgentSessionPaneChannelResult,
	type AgentSessionPaneSurface,
	createAgentSessionPaneChannel,
} from "./agentSessionWindowPaneChannel";

/** Only the strip crosses windows. The candidate and its backend stay with
 * the window that owns the run. The channel key is the agent ID. */
interface RehostPresentation {
	version: string | null;
	rowText: string | null;
	refused: boolean;
	refreshing: boolean;
}

export type AgentRehostSurface = AgentSessionPaneSurface<
	RehostPresentation,
	"update"
>;
export type AgentSessionRehostCommand = AgentSessionPaneChannelCommand<
	"agent_rehost",
	"update"
>;
export type AgentSessionRehostResult = AgentSessionPaneChannelResult<
	"agent_rehost",
	RehostPresentation
>;

export const agentSessionRehost = createAgentSessionPaneChannel<
	"agent_rehost",
	RehostPresentation,
	"update"
>({
	action: "agent_rehost",
	event: "dure://agent-session/agent-rehost",
	withdrawOnSourceReady: true,
	parsePresentation(value) {
		if (!isRecord(value)) return;
		const { version, rowText, refused, refreshing } = value;
		if (
			(version !== null && !isBackendReleaseVersion(version)) ||
			(rowText !== null && !boundedNonEmptyString(rowText, 4096)) ||
			typeof refreshing !== "boolean" ||
			typeof refused !== "boolean" ||
			// Only a refusal has both a row and a button to try again.
			refused !== (rowText !== null && version !== null)
		)
			return;
		return { version, rowText, refused, refreshing };
	},
	parseCommand: (value) => (value === "update" ? value : undefined),
	unavailableCode: "client_agent_rehost_unavailable",
	invalidCommand: "The agent update command is invalid.",
	receiptInvalid: "The agent update receipt is invalid.",
});
