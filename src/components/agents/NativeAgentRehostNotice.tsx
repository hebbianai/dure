import { useState } from "react";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { useAgentUpdateOffer } from "@/components/agents/useAgentUpdate";
import { Button } from "@/components/ui/button";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import type { AgentUpdateCandidate } from "@/lib/agents/agentUpdate";
import { t } from "@/lib/i18n";
import { requestManagedRecovery } from "@/lib/workspace/pane/paneMenuSignals";
import {
	PaneAgentUpdateError,
	updatePaneAgent,
} from "@/lib/workspace/pane/paneRehost";

/** The strip that heads the composer while only a newer Host would open
 * Send: why, and the way there. An agent on an older Dure gets "Update to
 * <release>", the guarded restart that waits for it to rest, and the strip
 * says why in that place when it has to wait. Otherwise it names Refresh,
 * which restarts the agent now. Only an agent on this computer has the
 * Conversation view this strip heads. */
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
	const [outcome, setOutcome] = useState<{ text: string; alert: boolean }>();
	const update = useAgentUpdateOffer(agentId);
	const run = (candidate: AgentUpdateCandidate) => {
		setOutcome(undefined);
		updatePaneAgent(candidate, paneId).catch((error: unknown) => {
			if (!(error instanceof PaneAgentUpdateError)) {
				setOutcome({
					text: t("workspace.rehost.failed", { error: String(error) }),
					alert: true,
				});
				return;
			}
			// A failed start shows the pane's repair strip; one that waits runs
			// on as it was.
			if (error.state.kind === "start_failed") requestManagedRecovery(paneId);
			setOutcome({
				text: error.message,
				alert: error.state.kind !== "waiting",
			});
		});
	};
	return (
		<ChatAlert
			tone={outcome?.alert ? "destructive" : "neutral"}
			surface="strip"
			role={outcome?.alert ? "alert" : "status"}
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
				{outcome?.text ??
					t(
						update
							? "agents.nativeChat.update.carriesOver"
							: "agents.update.refreshNow",
					)}
			</span>
		</ChatAlert>
	);
}
