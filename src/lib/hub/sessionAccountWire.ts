/**
 * The account round trip's wire shapes, between the hub and this window.
 *
 * A leaf: the IPC layer names the reply type, and the bridge that builds it
 * reaches the store, so keeping the shapes here keeps that edge acyclic.
 */

import type { HubRoundTripDispatch } from "@/lib/hub/roundTripDispatch";
import type { SignedOutObservation } from "@/lib/usage/signedOutDetail";

/** What the person read before confirming an account switch outside a
 * project's allowed accounts (#4643 Step B). Matches `OutsideProjectConfirm`
 * in `dure_hub_protocol::session_account`. */
interface OutsideProjectConfirmWire {
	agent_id: string;
	project_id: string;
	project_name: string;
	set_tag: string;
}

/** What the hub emits. Matches `SessionAccountRequest` in `hub/session_account.rs`. */
export interface HubSessionAccountDispatch extends HubRoundTripDispatch {
	session_id: string;
	/** Absent for a read. The hub only forwards a switch the person confirmed. */
	switch?: {
		action_id: string;
		/** Null is the provider's default account. */
		account_id: string | null;
		/** Present when the person confirmed switching outside the project's
		 * allowed accounts (#4643 Step B). */
		confirm_outside_project?: OutsideProjectConfirmWire;
	};
}

type SessionAccountUsageWindow = "five_hour" | "weekly";

/** A limit beside the account's general one, such as a model's own weekly
 * window. Matches `HubSeparateLimitReply` in `hub/commands.rs`. */
export interface SessionAccountSeparateLimitReply {
	/** The provider's name for it; absent when it gave none. */
	readonly name?: string;
	readonly usedPercent: number;
	/** Absent when the provider does not say which period it covers. */
	readonly window?: SessionAccountUsageWindow;
	/** The desktop's compact duration, e.g. `1d 2h`. */
	readonly resetsIn?: string;
}

/** When and how this account was observed signed out. Matches
 * `HubAccountSignedOutReply` in `hub/commands.rs`. */
export interface SessionAccountSignedOutReply {
	readonly sinceMs?: number;
	readonly lastSeen?: SignedOutObservation;
}

/** Confirmation context sent to the phone so a confirmed outside-project
 * switch names the exact agent, project, and account set the person read.
 * Matches `HubOutsideProjectConfirmReply` in `hub/commands.rs`. */
interface OutsideProjectConfirmReply {
	readonly agentId: string;
	readonly projectId: string;
	readonly projectName: string;
	readonly setTag: string;
}

/** One account the phone may pick. Matches `HubSessionAccountChoiceReply` in `hub/commands.rs`. */
export interface SessionAccountChoiceReply {
	readonly accountId: string | null;
	/** Absent for the provider's default account; the phone names it. */
	readonly label?: string;
	readonly current: boolean;
	readonly pending: boolean;
	readonly usage?: {
		readonly usedPercent: number;
		readonly window: SessionAccountUsageWindow;
		/** The desktop's compact duration, e.g. `3h 40m`. */
		readonly resetsIn?: string;
	};
	/** The separate limits the desktop's account rows list; absent when none is in use. */
	readonly separateLimits?: readonly SessionAccountSeparateLimitReply[];
	/** Whether the backend hosting the session ran an Agent on this account
	 * through Dure. Absent when it does not say, and for the default account. */
	readonly agentRan?: boolean;
	/** Nothing names this login: the phone names it in its own language
	 * with its ID. `label` says the same for a phone that predates this. */
	readonly unnamed?: true;
	/** Present when the hosting backend observed this account signed out. */
	readonly signedOut?: SessionAccountSignedOutReply;
	/** Epoch milliseconds when the provider says this sign-in ends, when known
	 * and still signed in. */
	readonly loginExpiresAtMs?: number;
	/** Present when the session's project restricts its allowed accounts and
	 * this account is not in that set; carries the project's display name. */
	readonly outsideProject?: string;
	/** Present when this main window can carry out a confirmed switch to this
	 * outside-project account from an allowed phone (#4643 Step B). */
	readonly outsideProjectConfirm?: OutsideProjectConfirmReply;
}

type HubSessionAccountOutcome =
	| "listed"
	| "switched"
	| "scheduled"
	| "in_progress"
	| "refused";

/** What this computer sends back. Matches `HubSessionAccountReply` in `hub/commands.rs`. */
export interface HubSessionAccountReply {
	outcome: HubSessionAccountOutcome;
	/** The session of the agent whose accounts are listed here. */
	sessionId?: string;
	accounts: SessionAccountChoiceReply[];
	detail?: string;
	code?: string;
}
