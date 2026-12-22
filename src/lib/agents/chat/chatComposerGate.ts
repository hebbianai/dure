/** The composer of a Chat Agent's conversation: whether its field takes
 * text and whether its Send is open, each closed by the first rule that
 * applies. The rules are the composer's own; what a closed one says, if
 * anything, is its surface's to choose. */

/** One name per rule that closes the field or Send. */
type ChatComposerClosedReason =
	/** The surface closed the conversation, such as a cloud thread that can
	 * no longer be resumed. */
	| "disabled"
	/** The draft is moving between windows. */
	| "draftMoving"
	/** A switch is replacing the Agent's runtime. */
	| "replacing"
	/** A pick the runtime takes in place waits for the backend's answer. */
	| "switching"
	/** A send of this composer is on its way: its files are being saved
	 * where the Agent runs, or the session has it. */
	| "submitting"
	/** The session is not connected to the conversation. */
	| "sessionNotReady"
	/** The session has a send or a queue edit in flight, from any surface. */
	| "sending"
	/** The session keeps a send it could not confirm, offered as Retry or
	 * Edit, and takes no other until that one is settled. */
	| "unconfirmed"
	/** The provider has exited and no Resume has relaunched it. */
	| "providerExited"
	/** Nothing is written and no file is attached. */
	| "empty";

type ChatComposerGateState =
	| { readonly kind: "ready" }
	| { readonly kind: "closed"; readonly reason: ChatComposerClosedReason };

const READY: ChatComposerGateState = { kind: "ready" };

function firstClosed(
	rules: readonly (readonly [ChatComposerClosedReason, boolean])[],
): ChatComposerGateState {
	const closed = rules.find(([, applies]) => applies);
	return closed ? { kind: "closed", reason: closed[0] } : READY;
}

/** The field and Send close for different rules. Replacing the runtime
 * closes only the field: Send closes for the switch that replaces it
 * (`switching`), and a send refuses a runtime being replaced in its own last
 * checks. A switch the runtime takes in place, a send kept unconfirmed and
 * an exited provider leave the draft open to write and close only Send. */
export function chatComposerGate({
	disabled,
	draftMoving,
	replacing,
	switching,
	submitting,
	sessionReady,
	sessionSending,
	unconfirmedSend,
	providerExited,
	hasContent,
}: {
	disabled: boolean;
	draftMoving: boolean;
	replacing: boolean;
	switching: boolean;
	submitting: boolean;
	/** The session's phase is `ready`. */
	sessionReady: boolean;
	sessionSending: boolean;
	/** The session's `retryTurnAvailable`. */
	unconfirmedSend: boolean;
	providerExited: boolean;
	/** The draft has text other than whitespace, or a file. */
	hasContent: boolean;
}): {
	/** Whether the field takes text. */
	readonly input: ChatComposerGateState;
	/** Whether Send is open. */
	readonly send: ChatComposerGateState;
} {
	return {
		input: firstClosed([
			["disabled", disabled],
			["draftMoving", draftMoving],
			["replacing", replacing],
			["submitting", submitting],
			["sessionNotReady", !sessionReady],
			["sending", sessionSending],
		]),
		send: firstClosed([
			["disabled", disabled],
			["draftMoving", draftMoving],
			["switching", switching],
			["submitting", submitting],
			["sessionNotReady", !sessionReady],
			["sending", sessionSending],
			["unconfirmed", unconfirmedSend],
			["providerExited", providerExited],
			["empty", !hasContent],
		]),
	};
}
