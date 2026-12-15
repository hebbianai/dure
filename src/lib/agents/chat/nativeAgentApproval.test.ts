import { describe, expect, it } from "vitest";
import type { AgentApprovalRequest } from "@/lib/agents/approvalRequest";
import {
	nativeAgentApprovalCardRequest,
	nativeAgentApprovalChoice,
	nativeAgentApprovalDecisions,
	presentNativeAgentApprovalError,
} from "@/lib/agents/chat/nativeAgentApproval";

const request: AgentApprovalRequest = {
	toolName: "Bash",
	summary: "cargo test",
	choices: ["approve", "deny"],
	alwaysRule: "Bash(cargo test *)",
};

describe("native agent approvals", () => {
	it("offers exactly the provider's answers and maps them back", () => {
		expect(nativeAgentApprovalDecisions(request)).toEqual([
			"allow",
			"deny",
			"allow_always",
		]);
		expect(nativeAgentApprovalChoice(request, { decision: "allow" })).toBe(
			"approve",
		);
		expect(
			nativeAgentApprovalChoice(request, { decision: "allow_always" }),
		).toBe("approve_always");
		for (const answer of [undefined, "allow", { decision: "toString" }, {}]) {
			expect(nativeAgentApprovalChoice(request, answer)).toBeUndefined();
		}
	});

	it("offers Always allow only beside the rule it saves", () => {
		for (const onlyOnce of [
			{ ...request, alwaysRule: undefined },
			{
				...request,
				choices: ["approve", "approve_always", "deny"] as const,
				alwaysRule: undefined,
			},
		]) {
			expect(nativeAgentApprovalDecisions(onlyOnce)).toEqual(["allow", "deny"]);
			expect(
				nativeAgentApprovalChoice(onlyOnce, { decision: "allow_always" }),
			).toBeUndefined();
		}
		// None of it while the request is answered in the terminal.
		expect(nativeAgentApprovalDecisions({ ...request, choices: [] })).toEqual(
			[],
		);
	});

	it("renders as a permission request named by the approval", () => {
		const card = nativeAgentApprovalCardRequest(
			{ attentionId: "attention-3", request },
			{ agentId: "agent-1", terminalEpoch: "terminal-1" },
		);
		expect(card.request).toMatchObject({
			requestId: "attention-3",
			kind: "permission",
			payload: {
				toolName: "Bash",
				presentation: { description: "cargo test" },
			},
		});
		expect(card.runtime.runtimeGeneration).toBe("terminal-1");
	});

	it("names a stale or undeliverable answer and keeps its token", () => {
		const changed = presentNativeAgentApprovalError({
			code: "agent_runtime_native_answer_changed",
			atMs: 1_000,
		});
		expect(changed.detail).toBe("agent_runtime_native_answer_changed");
		expect(changed.atMs).toBe(1_000);
		expect(changed.message).not.toBe(changed.detail);
		const unknown = presentNativeAgentApprovalError({
			code: "something_else",
			atMs: 1_000,
		});
		expect(unknown.message).not.toBe("something_else");
	});
});
