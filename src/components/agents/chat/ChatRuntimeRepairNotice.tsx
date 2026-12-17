import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { Button } from "@/components/ui/button";
import type { ActionErrorPresentation } from "@/lib/agents/chat/actionErrorPresentation";
import { t } from "@/lib/i18n";

/** A change to the session's runtime, such as an account switch, that did
 * not start it, as the composer shows it: the pane owns it and its Resume,
 * and its large window mirrors both. */
export interface ChatRuntimeRepairView {
	/** Why its provider did not start, in the provider's diagnostic code. */
	readonly providerCode: string;
	readonly resuming: boolean;
	/** Why the last Resume did not restart the session. */
	readonly failure?: ActionErrorPresentation;
	/** Restarts the session as it was before that change. */
	resume(): void;
}

/** The strip that heads the composer while a change to the session's
 * runtime did not start it: that nothing runs, why it did not start, what
 * became of the last Resume, and Resume. */
export function ChatRuntimeRepairNotice({
	view: { providerCode, resuming, failure, resume },
	disabled,
}: {
	view: ChatRuntimeRepairView;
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
					onClick={resume}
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
					detail: providerCode,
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
