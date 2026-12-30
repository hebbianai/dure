/**
 * The provider move's wire shapes, between the hub and this window (#2857).
 *
 * The answer is the phone's own document (`dure_hub_protocol::provider_move`),
 * so its names are that document's; the hub fills only its version.
 */

import type { HubRoundTripDispatch } from "@/lib/hub/roundTripDispatch";

/** What the hub emits. Matches `ProviderMoveRequest` in the hub. */
export interface HubProviderMoveDispatch extends HubRoundTripDispatch {
	session_id: string;
	/** Absent for a read. */
	press?: ProviderMovePress;
}

export interface ProviderMovePress {
	action_id: string;
	agent_id: string;
	wish:
		| { kind: "move"; from_provider: string; to_provider: string; account_id: string | null }
		| { kind: "cancel"; change_id: string };
}

interface UsageReply {
	readonly used_percent: number;
	readonly window: "five_hour" | "weekly";
	readonly resets_in?: string;
}

export interface ProviderMoveLoginReply {
	readonly account_id?: string;
	readonly label?: string;
	readonly unnamed?: true;
	readonly selectable: boolean;
	/** Why not: `outside_project`, `signed_out`, `at_limit`, or
	 * `on_computer` for what only the computer can say. */
	readonly reason?: "outside_project" | "signed_out" | "at_limit" | "on_computer";
	readonly usage?: UsageReply;
	readonly separate_limits?: readonly (Partial<UsageReply> & { readonly name?: string; readonly used_percent: number })[];
	readonly signed_out?: { readonly since_ms?: number; readonly last_seen?: string };
	readonly login_expires_at_ms?: number;
	readonly outside_project?: string;
}

export interface ProviderMoveOfferReply {
	agent_id: string;
	from_provider: string;
	to_provider: string;
	after: "goes_on" | "waits_for_message" | "when_turn_ends";
	held?: "plan" | "other_change";
	logins: ProviderMoveLoginReply[];
	waiting?: { change_id: string; account_id?: string };
	/** Why the last move that waited wasn't made, in this computer's language,
	 * and as a word the phone may have its own sentence for. */
	ended?: string;
	ended_code?: "at_limit" | "folder_untrusted" | "still_working";
}

export interface HubProviderMoveReply {
	outcome:
		| "listed"
		| "moved"
		| "scheduled"
		| "in_progress"
		| "cancelled"
		| "already_elsewhere"
		| "asks_folder"
		| "refused";
	offer?: ProviderMoveOfferReply;
	provider?: string;
	session_id?: string;
	folder_operation_id?: string;
	detail?: string;
	code?: string;
}
