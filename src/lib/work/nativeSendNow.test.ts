import { describe, expect, it } from "vitest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { canSendQueuedNow } from "@/lib/work/nativeSendNow";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";

const workingRuntime: HmuxAgentRuntimeState = {
	terminalEpoch: "epoch-1",
	revision: "4",
	observedThroughOutputSeq: "10",
	source: "provider_event",
	lifecycle: "running",
	activity: "working",
	attention: "none",
	programStatus: { state: "working", app: "antigravity" },
};

describe("canSendQueuedNow", () => {
	const agy = agentFixture({
		id: "agent-agy",
		provider: "antigravity",
		runtimeBinding: managedBindingFixture({ sessionId: "sess-agy" }),
	});

	it("is true for a running managed Antigravity terminal actively working with an unanswered message", () => {
		expect(canSendQueuedNow(agy, workingRuntime, true)).toBe(true);
	});

	it("is false without an unanswered message, for non-Antigravity providers, or structured Chat agents", () => {
		expect(canSendQueuedNow(agy, workingRuntime, false)).toBe(false);
		expect(
			canSendQueuedNow(
				{ ...agy, provider: "claude" },
				workingRuntime,
				true,
			),
		).toBe(false);
		expect(
			canSendQueuedNow(
				{
					...agy,
					runtimeBinding: undefined,
					interactionProfile: {
						schemaVersion: 1,
						kind: "structured_protocol",
						backendProfileId: "local",
						interactionSessionId: "chat-1",
					},
				},
				workingRuntime,
				true,
			),
		).toBe(false);
	});

	it("is false when the agent is waiting, blocked, attention-pending, or missing program working status", () => {
		expect(
			canSendQueuedNow(agy, { ...workingRuntime, activity: "waiting" }, true),
		).toBe(false);
		expect(
			canSendQueuedNow(
				agy,
				{ ...workingRuntime, attention: "approval_required" },
				true,
			),
		).toBe(false);
		expect(
			canSendQueuedNow(
				agy,
				{ ...workingRuntime, programStatus: { state: "blocked", app: "antigravity" } },
				true,
			),
		).toBe(false);
		expect(
			canSendQueuedNow(
				agy,
				{ ...workingRuntime, programStatus: undefined },
				true,
			),
		).toBe(false);
	});
});
