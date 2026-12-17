import { X } from "lucide-react";
import { useContinuedConversationNote } from "@/components/sessions/useContinuedConversationNote";
import { DockedSessionMessage } from "@/components/terminal/SessionRegion";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import { dismissContinuedConversation } from "@/lib/sessions/recovery/continuedConversationNotes";
import type { Agent } from "@/types";

export function DismissContinuedNote({ agentId }: { agentId: string }) {
	return (
		<IconButton
			title={t("common.close")}
			onClick={() => dismissContinuedConversation(agentId)}
		>
			<X />
		</IconButton>
	);
}

/** One muted line, once, on a pane that switched by itself to the Agent that
 * continues its conversation on another account. It never takes the focus. */
export function ContinuedConversationNote({ agent }: { agent: Agent }) {
	const text = useContinuedConversationNote(agent);
	if (!text) return null;
	return (
		<DockedSessionMessage>
			<div className="flex min-h-6 items-center gap-3">
				<p
					role="status"
					className="min-w-0 flex-1 text-xs leading-4 text-muted-foreground"
				>
					{text}
				</p>
				<DismissContinuedNote agentId={agent.id} />
			</div>
		</DockedSessionMessage>
	);
}
