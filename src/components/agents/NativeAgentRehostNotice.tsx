import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import type { AgentRehostSurface } from "@/lib/workspace/window/agentSessionWindowRehost";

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
	surface,
}: {
	/** Names the message, so the input it heads is described by it. */
	id: string;
	message: string;
	surface: AgentRehostSurface;
}) {
	const { version, refreshing, rowText, refused } = surface.presentation;
	return (
		<ChatAlert
			tone={refused ? "destructive" : "neutral"}
			surface="strip"
			role={refused ? "alert" : "status"}
			action={
				version && (
					<Button
						type="button"
						size="xs"
						variant="attention"
						disabled={refreshing}
						onClick={() => void surface.run("update")}
					>
						{t("agents.update.paneAction", { version })}
					</Button>
				)
			}
		>
			<span id={id} data-selectable className="block">
				{message}
			</span>
			<span data-selectable className="block text-muted-foreground">
				{rowText ??
					t(version ? "agents.update.betweenTurns" : "agents.update.refreshNow")}
			</span>
		</ChatAlert>
	);
}
