import { useState } from "react";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { Button } from "@/components/ui/button";
import { usePaneActionPending } from "@/components/workspace/useNamedPaneAction";
import { t } from "@/lib/i18n";
import { rehostPaneOnCurrentBuild } from "@/lib/workspace/pane/paneRehost";

/** The strip that heads the composer while only a rehost would open Send:
 * why, and the pane menu's own Rehost on current build, which moves the
 * agent to a Host on this build and carries its conversation over. A rehost
 * stops the step in progress, so the strip says so before it is asked for,
 * and says why in that place when one fails. */
export function NativeAgentRehostNotice({
	id,
	message,
	source,
	paneId,
}: {
	/** Names the message, so the input it heads is described by it. */
	id: string;
	message: string;
	/** What the rehost replaces (`managedAgentBuildRehostSource`). */
	source: string;
	/** The pane that presents the agent, which shows the rehost in progress. */
	paneId: string;
}) {
	const busy = usePaneActionPending(paneId, "rehost");
	const [failure, setFailure] = useState<string>();
	const rehost = () => {
		setFailure(undefined);
		rehostPaneOnCurrentBuild(source, paneId).catch((error: unknown) =>
			setFailure(t("workspace.rehost.failed", { error: String(error) })),
		);
	};
	return (
		<ChatAlert
			tone={failure ? "destructive" : "neutral"}
			surface="strip"
			role={failure ? "alert" : "status"}
			action={
				<Button
					type="button"
					size="xs"
					variant="attention"
					disabled={busy}
					onClick={rehost}
				>
					{t(busy ? "workspace.rehost.progress" : "workspace.rehost.action")}
				</Button>
			}
		>
			<span id={id} data-selectable className="block">
				{message}
			</span>
			<span data-selectable className="block text-muted-foreground">
				{failure ?? t("agents.nativeChat.rehost.interrupts")}
			</span>
		</ChatAlert>
	);
}
