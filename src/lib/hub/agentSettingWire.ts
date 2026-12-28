/**
 * The agent setting round trip's wire shapes, shared by this desktop and the
 * phone (`dure-hub-protocol/src/agent_setting.rs`).
 *
 * A leaf with no desktop state: the phone imports it, and the presentation
 * type that lists the kinds stays free of the store.
 */

import type { ModelWaitAfter } from "@/lib/agents/chat/modelChangeWait";

/** Every setting kind the phone's menu can change on this desktop, in the
 * catalog's words and the menu's order. A row's `presentation.agentSettings`
 * lists those it offers for its agent. */
export const HUB_AGENT_SETTING_KINDS = [
	"recovery_pinned",
	"notifications_muted",
] as const;

/** A setting and the value to give it. Mirrors `AgentSetting`. */
export type HubAgentSetting =
	| { readonly kind: "notifications_muted"; readonly muted: boolean }
	| { readonly kind: "recovery_pinned"; readonly pinned: boolean }
	/** Pressed on the card of a stopped agent, never in the menu: the row's
	 * `goOnWithModel` offers it. */
	| { readonly kind: "go_on_with_model"; readonly stop: string; readonly model: string };

export type HubAgentSettingKind = (typeof HUB_AGENT_SETTING_KINDS)[number];

/** The model an agent that a limit stopped can go on with (#4621), as its row
 * offers it. Mirrors `catalog::ModelOffer`. */
export interface HubModelOffer {
	/** The provider's name for the group of models whose limit is used up. */
	readonly group: string;
	/** The stop it goes on from. */
	readonly stop: string;
	readonly model: string;
	/** What the provider calls `model`. */
	readonly name: string;
	/** The agent changes its model now. */
	readonly moving?: true;
	/** What the last press came to. The phone reads a word it doesn't know as
	 * `unconfirmed`. */
	readonly failed?: "unchanged" | "unconfirmed" | "untold";
}

/** A change to another model that waits (#4621), for the card of the agent that
 * a limit stopped. Mirrors `catalog::ModelChangeWait`. */
export interface HubModelChangeWait {
	/** The provider's name for the group of models whose limit is used up. */
	readonly group: string;
	/** What the provider calls the model that takes over. */
	readonly name: string;
	/** The phone reads a word it doesn't know as `rest`. */
	readonly after: ModelWaitAfter;
	/** This computer tells the agent to go on then. */
	readonly told?: true;
}

/** The agent changed to another model after a limit, and the message to go on
 * didn't reach it (#4621). Mirrors `catalog::GoOnUntold`. */
export interface HubGoOnUntold {
	/** What the provider calls the model it runs now. */
	readonly name: string;
}

/** What the hub emits. Matches `AgentSettingRequest` in `hub/agent_setting.rs`. */
export interface HubAgentSettingDispatch {
	readonly request_id: string;
	readonly agent_id: string;
	readonly setting: HubAgentSetting;
}

/**
 * Why a setting was not applied. Mirrors `AgentSettingRefusal`; a reason a
 * newer desktop adds reaches this side as `unknown`. The phone words each
 * one (`mobile/src/agentSettings.ts`).
 */
export type HubAgentSettingRefusal =
	| "invalid_request"
	| "agent_unknown"
	| "screen_unreachable"
	| "screen_silent"
	| "apply_failed"
	| "unknown";

/** What this computer sends back. Matches `HubAgentSettingReply` in `hub/commands.rs`. */
export interface HubAgentSettingReply {
	readonly applied: boolean;
	readonly code?: HubAgentSettingRefusal;
	readonly detail?: string;
}
