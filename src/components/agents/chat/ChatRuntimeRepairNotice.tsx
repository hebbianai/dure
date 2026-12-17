import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import type { AgentRuntimeRepairView } from "@/components/agents/chat/useAgentRuntimeRepair";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";

/** The strip that heads the composer while a change to the session's
 * runtime, such as an account switch, did not start it: that nothing runs
 * and queued messages wait, why it did not start, what became of the last
 * Resume, and Resume, which restarts it as it was before that change. */
export function ChatRuntimeRepairNotice({
	view: { repair, resuming, failure, resume },
	disabled,
}: {
	view: AgentRuntimeRepairView;
	disabled: boolean;
}) {
	return (
		<ChatAlert
			tone="warn"
			surface="strip"
			role="status"
			action={
				<Button
					type="button"
					size="xs"
					variant="attention"
					disabled={disabled || resuming}
					onClick={() => void resume()}
				>
					{t(
						resuming ? "agents.chat.resumingSession" : "agents.chat.resumeSession",
					)}
				</Button>
			}
		>
			<ActionErrorText
				className="block"
				presentation={{
					message: t("agents.chat.runtimeRepair"),
					detail: repair.providerCode,
				}}
			/>
			{failure && (
				<ActionErrorText
					className="block text-muted-foreground"
					presentation={{
						...failure,
						message: t("agents.chat.resumeFailed", { reason: failure.message }),
					}}
				/>
			)}
		</ChatAlert>
	);
}
