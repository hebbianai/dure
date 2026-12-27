import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { useSendUnconfirmedAgain } from "@/components/agents/chat/ChatTurnFailureActions";
import { Button } from "@/components/ui/button";
import { unconfirmedMessage } from "@/lib/agents/chat/failedTurnResend";
import { t } from "@/lib/i18n";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";

/** Dure's word, under a person's message, that its delivery could not be
 * confirmed (#4301): the sentence and the act the composer's own unconfirmed
 * send has. It asks the person to look, and nothing failed for certain, so
 * its tone is on the glyph and it is no alert. Retry sends `markdown`'s
 * message as a new one. It is offered while that message is the person's
 * `newest` and their session can send; a message they sent since has taken
 * its place. Where the page does not hold the message, the line stands alone
 * and offers nothing. Retry is the chat's quiet action, and goes below the
 * sentence where the two do not fit on one line. */
export function ChatDeliveryUnconfirmed({
	markdown,
	newest = false,
}: {
	markdown?: string;
	newest?: boolean;
}) {
	const send = useSendUnconfirmedAgain();
	const message =
		newest && markdown !== undefined ? unconfirmedMessage(markdown) : undefined;
	return (
		<div className="mt-2 flex justify-end">
			<ChatAlert
				tone="warn"
				surface="strip"
				role="status"
				data-slot="delivery-unconfirmed"
				className="w-fit max-w-[85%] border-b-0 p-0 text-muted-foreground"
			>
				<div className="flex flex-wrap items-center justify-end gap-2">
					<span className="min-w-0">
						{t("ipc.agentConversation.deliveryUnconfirmed")}
					</span>
					{send && message !== undefined && (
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
								onClick={() => send(message)}
							>
								{t("agents.chat.retrySend")}
							</Button>
						</span>
					)}
				</div>
			</ChatAlert>
		</div>
	);
}
