import { useState } from "react";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { usePaneAgentUpdate } from "@/components/agents/useAgentUpdate";
import { Button } from "@/components/ui/button";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import type { AgentUpdateCandidate } from "@/lib/agents/agentUpdate";
import { agentUpdatePaneText } from "@/lib/agents/agentUpdateText";
import { t } from "@/lib/i18n";
import { requestManagedRecovery } from "@/lib/workspace/pane/paneMenuSignals";
import {
	PaneAgentUpdateError,
	updatePaneAgent,
} from "@/lib/workspace/pane/paneRehost";

/** The strip that heads the composer while only a newer Host would open
 * Send: why, and the way there. An agent on an older Dure gets "Update to
 * <release>", the guarded restart that waits for it to rest. Once the Update
 * agents run has it in hand, as after a refusal for now, the strip says what
 * that run's row says, with no button: it was already asked. Otherwise it
 * names Refresh, which restarts the agent now. Only an agent on this
 * computer has the Conversation view this strip heads. */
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
	/** The pane that presents the agent, which shows the update in progress. */
	paneId: string;
}) {
	const busy = usePaneActionPending(paneId, "rehost");
	const [failure, setFailure] = useState<string>();
	const { offer: update, held } = usePaneAgentUpdate(agentId);
	const heldText =
		held &&
		agentUpdatePaneText(held.state, {
			from: held.fromVersion,
			to: held.toVersion,
		});
	const run = (candidate: AgentUpdateCandidate) => {
		setFailure(undefined);
		updatePaneAgent(candidate, paneId).catch((error: unknown) => {
			if (!(error instanceof PaneAgentUpdateError)) {
				setFailure(t("workspace.rehost.failed", { error: String(error) }));
				return;
			}
			// One refused for now is the run's to ask again; its row speaks.
			if (error.state.kind === "waiting") return;
			// A failed start shows the pane's repair strip.
			if (error.state.kind === "start_failed") requestManagedRecovery(paneId);
			setFailure(error.message);
		});
	};
	const alert = !heldText && failure !== undefined;
	return (
		<ChatAlert
			tone={alert ? "destructive" : "neutral"}
			surface="strip"
			role={alert ? "alert" : "status"}
			action={
				update && (
					<Button
						type="button"
						size="xs"
						variant="attention"
						disabled={busy}
						onClick={() => run(update)}
					>
						{t(busy ? "agents.update.paneUpdating" : "agents.update.paneAction", {
							version: update.toVersion,
						})}
					</Button>
				)
			}
		>
			<span id={id} data-selectable className="block">
				{message}
			</span>
			<span data-selectable className="block text-muted-foreground">
				{heldText ||
					failure ||
					t(
						update
							? "agents.nativeChat.update.carriesOver"
							: "agents.update.refreshNow",
					)}
			</span>
		</ChatAlert>
	);
}
