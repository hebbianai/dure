/** New in Work, after Codex exited before naming a thread. */
export function cloudStartRefused(long: boolean, backend: { id: string; generation: string }) {
	const executionProfile = { kind: "provider_default" };
	const worktree = { kind: "cloud" as const };
	const agentId = "agent-1";
	const operationId = "start-1";
	const code = "cloud_start_refused";
	const detail = long
		? `thread/start failed: upstream rejected the request. Request ID: ${"a8312d07bf59".repeat(16)}`
		: "thread/start failed: service temporarily unavailable";
	return {
		worktree,
		place: { schemaVersion: 1, destination: { kind: "cloud",
			refused: { code, executionProfile, agentId, operationId, alternative: "codex-personal" } } },
		start: { schemaVersion: 1, receipt: {
			schemaVersion: 1, operationId, state: "retry_required", terminalCode: null,
			recovery: { kind: "retry_required", stage: "structured_prompt_delivery", failed_attempt: 1,
				error_code: code, error_detail: detail },
			plan: { agentId, authority: { backendId: backend.id, backendGeneration: backend.generation },
				launch: { interactionProfile: "structured_protocol" },
				request: { agentName: "review-the-cache", providerId: "codex", executionProfile, worktree } },
		} },
	};
}
