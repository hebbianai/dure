import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { useSendUnconfirmedAgain } from "@/components/agents/chat/ChatTurnFailureActions";
import { Button } from "@/components/ui/button";
import { t } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { cn } from "@/lib/utils";

/** Dure's word, under a person's message, that its delivery could not be
 * confirmed (#4301): the sentence the composer's own unconfirmed send has. It
 * asks the person to look, and nothing failed for certain, so its tone is on
 * the glyph and it is no alert. Retry sends the message `clientMessageId` as
 * a new one, once, while it is the one the session can send again
 * (`unconfirmedToSendAgain`): the plain word, as under a failed turn, since
 * it is not the same send again. A line that stands alone names no
 * message and offers nothing. Retry is the chat's quiet action, and goes
 * below the sentence where the two do not fit on one line. */
export function ChatDeliveryUnconfirmed({
	clientMessageId,
}: {
	clientMessageId?: string | null;
}) {
	const send = useSendUnconfirmedAgain(clientMessageId);
	return (
		<div className={cn("flex justify-end", clientMessageId && "mt-2")}>
			<ChatAlert
				tone="warn"
				surface="strip"
				data-slot="delivery-unconfirmed"
				className="w-fit max-w-[85%] border-b-0 p-0 text-muted-foreground"
			>
				<div className="flex flex-wrap items-center justify-end gap-2">
					<span className="min-w-0">
						{t("ipc.agentConversation.deliveryUnconfirmed")}
					</span>
					{send && (
						// One line tall: the control hangs on the sentence's line and
						// never sets the row's height, so the sentence stays level
						// with its glyph.
						<span className="flex h-[1lh] max-w-full min-w-0 items-center">
							<Button
								type="button"
								size="xs"
								variant="outline"
								wrap
								className={CHAT_QUIET_ACTION}
								onClick={send}
							>
								{t("common.retry")}
							</Button>
						</span>
					)}
				</div>
			</ChatAlert>
		</div>
	);
}
