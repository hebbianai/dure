/**
 * The agent removal round trip's wire shapes, shared by this desktop and the
 * phone (`dure-hub-protocol/src/agent_remove.rs`).
 *
 * A leaf with no desktop state: the phone imports it directly.
 */

/** What the hub emits. Matches `AgentRemoveRequest` in `phone-hub/src/agent_remove.rs`. */
export interface HubAgentRemoveDispatch {
	readonly request_id: string;
	readonly agent_id: string;
	readonly action_id: string;
}

/**
 * Why the computer did not remove the agent. Mirrors `AgentRemoveRefusal`; a
 * reason a newer computer adds reaches this side as `unknown`.
 */
export type HubAgentRemoveRefusal =
	| "invalid_request"
	| "agent_unknown"
	| "screen_unreachable"
	| "screen_silent"
	| "source_retained"
	| "remove_failed"
	| "unknown";

/** What this computer sends back. Matches `HubAgentRemoveReply` in `hub/commands.rs`. */
export interface HubAgentRemoveReply {
	readonly removed: boolean;
	readonly code?: HubAgentRemoveRefusal;
	readonly detail?: string;
}
