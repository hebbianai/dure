import { notifyTerminalEvent } from "@/lib/agents/agentAttentionNotifier";
import { t } from "@/lib/i18n";
import {
	endedByItself,
	type HmuxSessionExitReceipt,
} from "@/lib/terminal/structuredTerminalRecord";

/** Tells the person that a free terminal's program ended, unless someone
 * ended it or this end was told before. */
export function notifyTerminalEnded(
	sessionId: string,
	receipt: HmuxSessionExitReceipt,
): void {
	if (!endedByItself(receipt)) return;
	void notifyTerminalEvent(
		sessionId,
		"exited",
		t("app.notifications.terminalEnded"),
		`terminal-ended:${sessionId}`,
	);
}
