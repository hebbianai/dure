import type { PrincipalId, TeamMessage } from "@/lib/team/teamModel";

/** The agent rests, and still nothing took the message up. */
export const DELIVERY_WAITING = "delivery.waiting";
/** Antigravity's usage-limit menu is open below its prompt. */
export const DELIVERY_LIMIT_MENU = "delivery.limit_menu";
/** Nobody knows whether the agent received it. */
export const DELIVERY_UNCONFIRMED = "delivery.unconfirmed";

/** The agent will never get it, or nobody can tell: the person may send it
 * again. */
const SEND_AGAIN: ReadonlySet<string> = new Set([
	DELIVERY_UNCONFIRMED,
	"delivery.person_prompt",
	"delivery.agent_exited",
	"delivery.write_failed",
	"delivery.failed",
]);

export const canSendAgain = (reason: string): boolean => SEND_AGAIN.has(reason);

/** The client id `message` is sent again to `agent` under: always the same, so
 * however often it is sent again, its words stand there once more only. */
export const sentAgainAs = (message: TeamMessage, agent: PrincipalId): string => `again-${message.id}-${agent}`;

export const AGENT_STEP = "agent.step";

const WAITING = new Set([
	AGENT_STEP,
	"agent.approval",
	"agent.question",
	DELIVERY_WAITING,
	DELIVERY_LIMIT_MENU,
	DELIVERY_UNCONFIRMED,
]);

/** A hold is evidence about this particular message. The page's default
 * status and conversation-wide read and reply positions can run ahead of it. */
export function visibleReceipt(message: TeamMessage) {
	if (message.notDelivered?.length || message.receipt === "none") return undefined;
	// The Host starts every stored message at "sent", even before a wake.
	return message.receipt === "sent" ? "saved" : message.receipt;
}

/** A previous version may already have reached the agent while this one waits. */
export function deleteAfterRead(message: TeamMessage): boolean {
	const receipt = visibleReceipt(message);
	return receipt === "read" || receipt === "answered" || message.agentDelivery?.previouslyTaken === true;
}

export function editGoesToAgent(message: TeamMessage): boolean {
	if (!message.agentDelivery || message.receipt === "none" || message.receipt === "waits") return false;
	return !message.notDelivered?.some(({ reason }) => canSendAgain(reason));
}

/** Match Rust split_whitespace, including its treatment of U+FEFF. */
export function editedReceipt(held: TeamMessage, body: string) {
	if (held.receipt !== "inSession" && held.receipt !== "read" && held.receipt !== "answered") return held.receipt;
	const words = (text: string) => text.replace(/\p{White_Space}+/gu, " ").replace(/^ | $/g, "");
	return words(held.body) === words(body) ? held.receipt : "sent";
}

export function hasDeliveryWait(messages: readonly TeamMessage[]): boolean {
	return messages.some((message) => message.agentDelivery?.retractionTaken === false || message.notDelivered?.some(({ reason }) => WAITING.has(reason)));
}

/** A visible personal message still waits for its backend receipt to move. */
export function hasUnansweredReceipt(messages: readonly TeamMessage[]): boolean {
	return messages.some((message) => message.agentDelivery?.retractionTaken === false ||
		(message.deletedAtMs === undefined && (message.receipt === "sent" || message.receipt === "inSession" || message.receipt === "read")));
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
