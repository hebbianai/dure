/** Invented backend DTOs for phone New captures; never a defaults authority. */
import type { NewAnswer, NewOffer, NewResult } from "../src/newAgent";
export const newOffer: NewOffer = {
	schemaVersion: 1,
	projects: [
		{
			projectId: "demo-project",
			name: "Website",
			pathHint: "~/Projects/Website",
		},
		{ projectId: "demo-notes", name: "Notes", pathHint: "~/Projects/Notes" },
	],
	agents: [
		{
			agentId: "agent-lead",
			name: "website-lead",
			projectId: "demo-project",
			current: true,
			leads: true,
		},
	],
	providers: [
		{ providerId: "claude", label: "Claude Code" },
		{ providerId: "codex", label: "Codex" },
	],
	accounts: [
		{
			label: "Work",
			executionProfile: {
				kind: "credential_reference",
				reference_id: "demo-work",
			},
		},
		{
			label: "Personal",
			executionProfile: {
				kind: "credential_reference",
				reference_id: "demo-personal",
			},
		},
	],
	models: [
		{ id: "opus", label: "Opus" },
		{ id: "sonnet", label: "Sonnet" },
	],
	efforts: ["low", "medium", "high"],
	permissions: ["require_approvals", "auto_edit", "bypass_approvals"],
	defaults: {
		providerId: "claude",
		executionProfile: {
			kind: "credential_reference",
			reference_id: "demo-work",
		},
		model: "opus",
		effort: "high",
		permissionOverride: "require_approvals",
	},
	truncated: false,
};
export const newResult: NewResult = {
	schemaVersion: 1,
	receipt: {
		state: "succeeded",
		plan: {
			agentId: "agent-demo",
			request: { agentName: "improve-the-sign-in" },
		},
	},
	place: {
		kind: "project",
		projectId: "demo-project",
		path: "/Users/demo/Projects/Website",
	},
	conversation: { conversation: "conversation-demo", seq: 1 },
};
/** A start of Claude in a new worktree that stopped at `stage`. */
export const newFailed = (
	stage: string,
	code: string,
	detail?: string,
): NewResult => ({
	...newResult,
	receipt: {
		operationId: "operation-demo",
		state: "retry_required",
		recovery: {
			kind: "retry_required",
			stage,
			error_code: code,
			...(detail ? { error_detail: detail } : {}),
		},
		plan: {
			agentId: "agent-demo",
			request: {
				agentName: "improve-the-sign-in",
				providerId: "claude",
				worktree: { kind: "dedicated", branch: "agent/improve-the-sign-in" },
			},
		},
	},
	conversation: null,
});
/** A start whose message was written to the agent, or still is while the
 * computer records no reason (`code` null). */
export const newUncertain = (
	code: string | null,
	{
		updatedAtMs = Date.now(),
		conversation = newResult.conversation,
	}: { updatedAtMs?: number; conversation?: NewResult["conversation"] } = {},
): NewResult => ({
	...newResult,
	receipt: {
		...newResult.receipt!,
		state: "prompt_delivery_uncertain",
		recovery: { kind: "do_not_replay_prompt", error_code: code },
		updatedAtMs,
	},
	conversation,
});
export const answered = <T>(result: T): NewAnswer<T> => ({
	hub_agent_spawn_version: 1,
	result,
});
