import { describe, expect, it } from "vitest";
import { nativeAgentRequests } from "@/lib/agents/chat/nativeAgentRequests";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";

const runtime = (
	overrides: Partial<HmuxAgentRuntimeState>,
): HmuxAgentRuntimeState => ({
	terminalEpoch: "epoch-1",
	revision: "1",
	observedThroughOutputSeq: "1",
	lifecycle: "running",
	activity: "waiting",
	attention: "none",
	source: "provider_event",
	...overrides,
});

const approval = runtime({
	attention: "approval_required",
	attentionId: "attention-1",
	approvalRequest: {
		toolName: "Bash",
		summary: "cargo test",
		choices: ["approve", "deny"],
		dialogName: "approve Bash: cargo test",
	},
});

const question = (dialogName?: string) =>
	runtime({
		attention: "input_required",
		attentionId: "attention-2",
		questionRequest: {
			questions: [
				{
					question: "Which database?",
					options: [{ label: "Postgres" }, { label: "SQLite" }],
				},
			],
			...(dialogName ? { dialogName } : {}),
		},
	});

describe("the request a native agent waits on", () => {
	it("is an approval answered here while the Host offers its choices", () => {
		const requests = nativeAgentRequests(approval, undefined);
		expect(requests.approval?.attentionId).toBe("attention-1");
		expect(requests.answersHere).toBe(true);
		expect(requests.answersInTerminal).toBe(false);
		// The tool and command alone are not the whole request.
		expect(requests.unshown).toBe("other");
	});

	it("leads to the terminal while the Host offers no choices", () => {
		const inTerminal = runtime({
			...approval,
			approvalRequest: { toolName: "Bash", summary: "rm -f *", choices: [] },
		});
		const requests = nativeAgentRequests(inTerminal, undefined);
		expect(requests.approval).toBeDefined();
		expect(requests.answersHere).toBe(false);
		expect(requests.answersInTerminal).toBe(true);
		expect(requests.unshown).toBeUndefined();
	});

	it("is a question answered here only while its dialog takes an option", () => {
		const here = nativeAgentRequests(question("question dialog"), undefined);
		expect(here.answerable?.question).toBe("Which database?");
		expect(here.answersHere).toBe(true);
		const there = nativeAgentRequests(question(), undefined);
		expect(there.question).toBeDefined();
		expect(there.answerable).toBeUndefined();
		expect(there.answersInTerminal).toBe(true);
	});

	it("leaves once this surface's answer reached the terminal, and keeps a failed one beside its card", () => {
		const sent = nativeAgentRequests(approval, {
			attentionId: "attention-1",
			state: "sent",
		});
		expect(sent.approval).toBeUndefined();
		expect(sent.answersInTerminal).toBe(false);
		const failed = {
			attentionId: "attention-1",
			state: "failed" as const,
			failure: { code: "agent_runtime_native_answer_changed", atMs: 1 },
		};
		expect(nativeAgentRequests(approval, failed).answer).toBe(failed);
		// An answer to an earlier request says nothing of this one.
		const earlier = nativeAgentRequests(approval, {
			attentionId: "attention-0",
			state: "sent",
		});
		expect(earlier.approval).toBeDefined();
		expect(earlier.answer).toBeUndefined();
	});

	it("is nothing while the agent waits on no request or is not running", () => {
		for (const state of [
			undefined,
			runtime({}),
			runtime({ ...approval, lifecycle: "exited" }),
			// An older Host reports the wait without what it asks.
			runtime({ ...approval, approvalRequest: undefined }),
		]) {
			const requests = nativeAgentRequests(state, undefined);
			expect(requests.approval).toBeUndefined();
			expect(requests.question).toBeUndefined();
			expect(requests.answersHere).toBe(false);
			expect(requests.answersInTerminal).toBe(false);
		}
	});
});
