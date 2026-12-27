import type { ReactNode } from "react";

/** A failed attachment may outlive the Git checkout that originally hosted
 * its provider conversation. Inspection is advisory presentation state: it
 * must never become admission for the ordinary Resume action. */
export type TerminalAttachWorktreeStatus =
	| "present"
	| "missing"
	| "occupied"
	| "unavailable";

export interface TerminalAttachWorktreeRecovery {
	readonly path: string;
	readonly branch: string;
	readonly inspect: () => Promise<TerminalAttachWorktreeStatus>;
	/** Recreate or converge the exact recorded checkout. Never replaces an
	 * occupied path or a checkout owned by a different branch. */
	readonly recreate: () => Promise<unknown>;
}

/** Sign-in recovery the owning pane offers when its provider exited at the
 * sign-in screen (the runtime's typed `provider_exited_at_sign_in` failure).
 * Shown only for that failure; never inferred from terminal output. */
export interface TerminalAttachSignInRecovery {
	/** The pane's account, named in the notice when known. */
	readonly accountName?: string;
	/** Sign the pane's account in again. Absent where the pane cannot. */
	readonly signIn?: () => void;
	/** Choose another account for this pane. */
	readonly switchAccount?: () => void;
}

/** Another running Agent holds this pane's conversation. A conversation has
 * one writer, so resuming it here would be refused. */
interface TerminalAttachContinuation {
	readonly agentName: string;
	/** Bring that Agent forward. */
	readonly show: () => void;
}

export interface TerminalAttachRecovery {
	/** Exact source and chosen recovery target, independent of display text. */
	readonly ownerKey: string;
	/** Selects honest presentation and the matching named pane action. */
	readonly intent: "resume" | "start_fresh" | "reconnect";
	readonly resume: () => Promise<unknown>;
	/** Since when its backend says that the Agent rests (#3928): its session
	 * ended on purpose, and Resume wakes it. */
	readonly restingSinceMs?: number;
	readonly context: string;
	/** The owning pane is replacing this runtime. Keep its surface mounted,
	 * but do not offer or automatically start a competing recovery. */
	readonly transitioning?: boolean;
	/** An ended terminal can continue the restart its Host already owns. */
	readonly restart?: {
		readonly text: string;
		readonly action: string | undefined;
		readonly busy: boolean;
		readonly finish: () => void;
	};
	/** Self-heal once per failure episode. A confirmed missing worktree pauses
	 * self-healing so the user can choose restoration or fallback placement. */
	readonly automatic?: boolean;
	readonly worktree?: TerminalAttachWorktreeRecovery;
	/** Offered instead of self-healing after a sign-in exit. */
	readonly signIn?: TerminalAttachSignInRecovery;
	/** Asks how to sign the account in on its server, after a start that was
	 * refused because the server has no sign-in for it. `start` tries again. */
	readonly askServerSignIn?: (question: {
		readonly placement: "pane" | "card";
		/** The refusal, which says whether copying is a choice. */
		readonly refusal: string;
		readonly start: () => void;
	}) => ReactNode;
	/** Offered instead of every way to resume while it is present. */
	readonly continuation?: TerminalAttachContinuation;
	/** Whether another session holds the conversation is not known yet.
	 * Resuming could only be refused, so nothing is offered meanwhile. */
	readonly checkingContinuation?: boolean;
	/** Another session does, and no listed Agent can be shown for it. */
	readonly heldElsewhere?: boolean;
	/** Monotonic count of completed writer checks; lets a refused Resume forget
	 * its held-elsewhere failure once a later check confirms nobody holds it. */
	readonly continuationCheckRevision?: number;
	/** Opens the running unlisted session holding this conversation in Sessions.
	 * Absent when the holder is only starting or Sessions cannot show it. */
	readonly openHeldSession?: () => void;
	/** No exact resume target exists (for example, no recorded provider
	 * conversation, checkout, or project). Keeps the ended notice without
	 * offering a Resume button that cannot work. */
	readonly unresumable?: boolean;
	/** Takes the ended Agent off this surface: the way on when there is no
	 * session to resume or to show. */
	readonly close?: () => void;
	/** Starts a session the pane's binding names but no create ever made.
	 * Resolves true once the pane's binding names the started generation,
	 * which attaches by itself; false when there was nothing to start. */
	readonly startSession?: () => Promise<boolean>;
	/** The session runs on another computer: a failed start names its reason,
	 * which is usually about that computer. */
	readonly remote?: boolean;
}

/** What a pane's Reconnect runs: a session that was never created is started
 * (see `startSession`), and anything else attaches again. */
export function terminalReconnectAction(
	recovery: Pick<TerminalAttachRecovery, "startSession"> | undefined,
	reattach: () => Promise<unknown>,
): () => Promise<unknown> {
	const start = recovery?.startSession;
	if (!start) return reattach;
	return async () => ((await start()) ? { state: "started" } : reattach());
}

/** The reconnect recovery contract a structured terminal passes to its status
 * bar, preserving `startSession` so the bar knows a failed first start. */
export function terminalReconnectRecovery(
	recovery: TerminalAttachRecovery | undefined,
	ownerKey: string,
	fallbackContext: string,
	reconnect: () => Promise<unknown>,
): TerminalAttachRecovery {
	return {
		intent: "reconnect",
		ownerKey,
		resume: terminalReconnectAction(recovery, reconnect),
		context: recovery?.context ?? fallbackContext,
		transitioning: recovery?.transitioning,
		restart: recovery?.restart,
		...(recovery?.startSession ? { startSession: recovery.startSession } : {}),
		...(recovery?.askServerSignIn
			? { askServerSignIn: recovery.askServerSignIn }
			: {}),
	};
}
