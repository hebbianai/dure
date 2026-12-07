/**
 * The agent setting round trip's wire shapes, shared by this desktop and the
 * phone (`dure-hub-protocol/src/agent_setting.rs`).
 *
 * A leaf with no desktop state: the phone imports it, and the presentation
 * type that lists the kinds stays free of the store.
 */

/** Every setting kind this desktop applies for a phone, in the catalog's
 * words and the order the phone's menu lists them. A row's
 * `presentation.agentSettings` lists those it offers for its agent. */
export const HUB_AGENT_SETTING_KINDS = [
	"recovery_pinned",
	"notifications_muted",
] as const;

/** A setting and the value to give it. Mirrors `AgentSetting`. */
export type HubAgentSetting =
	| { readonly kind: "notifications_muted"; readonly muted: boolean }
	| { readonly kind: "recovery_pinned"; readonly pinned: boolean };

export type HubAgentSettingKind = HubAgentSetting["kind"];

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
