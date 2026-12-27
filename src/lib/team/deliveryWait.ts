import type { TeamMessage } from "@/lib/team/teamModel";

/** The agent is mid-step and has not taken the message yet. */
export const AGENT_STEP = "agent.step";
/** The agent rests, and still nothing took the message up. */
export const DELIVERY_WAITING = "delivery.waiting";

const WAITING = new Set([
	AGENT_STEP,
	"agent.approval",
	"agent.question",
	DELIVERY_WAITING,
	"delivery.unconfirmed",
]);

/** A hold is evidence about this particular message. The page's default
 * status and conversation-wide read and reply positions can run ahead of it. */
export function visibleReceipt(message: TeamMessage) {
	if (message.notDelivered?.length || message.receipt === "none") return undefined;
	// The Host starts every stored message at "sent", even before a wake.
	return message.receipt === "sent" ? "saved" : message.receipt;
}

export function hasDeliveryWait(messages: readonly TeamMessage[]): boolean {
	return messages.some((message) => message.notDelivered?.some(({ reason }) => WAITING.has(reason)));
}

/** A visible personal message still waits for its backend receipt to move. */
export function hasUnansweredReceipt(messages: readonly TeamMessage[]): boolean {
	return messages.some((message) => message.deletedAtMs === undefined && (message.receipt === "sent" || message.receipt === "read"));
}

/** A queue can drain between watches. Re-read only the displayed page while
 * its wait line remains, without overlapping requests or reading hidden views. */
export function followDeliveryWait(read: () => Promise<unknown>, visible: () => boolean): () => void {
	let stopped = false;
	let timer: ReturnType<typeof setTimeout>;
	const schedule = () => {
		timer = setTimeout(async () => {
			try {
				if (visible()) await read();
			} catch {
				// The page's read path owns its unavailable state. Try again
				// while the last page still shows that delivery waits.
			} finally {
				if (!stopped) schedule();
			}
		}, 6_000);
	};
	schedule();
	return () => {
		stopped = true;
		clearTimeout(timer);
	};
}
