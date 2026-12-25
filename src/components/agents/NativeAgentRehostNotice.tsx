import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { usePaneAgentUpdate } from "@/components/agents/useAgentUpdate";
import { Button } from "@/components/ui/button";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import { addAgentUpdate } from "@/lib/agents/agentUpdateRun";
import { agentRestartText, agentUpdatePaneText } from "@/lib/agents/agentUpdateText";
import { t } from "@/lib/i18n";

/** The strip that heads the composer while only a newer Host would open
 * Send: why, and the way there. An agent on an older Dure gets "Update to
 * <release>", which hands it to the Update agents run: the run restarts it
 * between turns. While the run has it in hand the strip says what that row
 * says, with no button, and one the run could not ask says why beside the
 * button. Otherwise it names Refresh, which restarts the agent now. Only an
 * agent on this computer has the Conversation view this strip heads. */
export function NativeAgentRehostNotice({
	id,
	message,
	agentId,
	paneId,
}: {
	/** Names the message, so the input it heads is described by it. */
	id: string;
	message: string;
	agentId: string;
	/** The pane that presents the agent: its Refresh in progress. */
	paneId: string;
}) {
	const refreshing = usePaneActionPending(paneId, "rehost");
	const { offer: update, held, refused, stoppedAt } = usePaneAgentUpdate(agentId);
	const row = held ?? refused;
	const rowText =
		row &&
		(row.restart && stoppedAt === undefined
			? agentRestartText(row, row.state)
			: agentUpdatePaneText(
					row.state,
					{ from: row.fromVersion, to: row.toVersion },
					stoppedAt,
				));
	return (
		<ChatAlert
			tone={refused ? "destructive" : "neutral"}
			surface="strip"
			role={refused ? "alert" : "status"}
			action={
				update && (
					<Button
						type="button"
						size="xs"
						variant="attention"
						disabled={refreshing}
						onClick={() => addAgentUpdate(update, agentUpdateBackend)}
					>
						{t("agents.update.paneAction", { version: update.toVersion })}
					</Button>
				)
			}
		>
			<span id={id} data-selectable className="block">
				{message}
			</span>
			<span data-selectable className="block text-muted-foreground">
				{rowText ??
					t(update ? "agents.update.betweenTurns" : "agents.update.refreshNow")}
			</span>
		</ChatAlert>
	);
}
