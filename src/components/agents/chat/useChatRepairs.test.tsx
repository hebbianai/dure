// @vitest-environment jsdom
import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useChatRepairs } from "@/components/agents/chat/useChatRepairs";
import type { RecoveryObservation } from "@/lib/agents/accountRecoveryContract";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationTypes";

const refresh = vi.hoisted(() => vi.fn());
vi.mock("@/lib/agents/agentRecoveryWaitRuntime", () => ({ refreshAgentRecovery: refresh }));

const failure = (reason: "provider_error" | "usage_limit" = "provider_error"): AgentTimelinePageV1["latestFailure"] => ({
	itemId: "failed-2",
	createdAtMs: 1_000,
	reason,
	userInput: "Fix it",
});
const attempt = (change: Partial<RecoveryObservation> = {}): RecoveryObservation => ({
	attemptId: "attempt-2",
	failureItemId: "failed-2",
	target: null,
	resumeAtMs: 16_000,
	stopped: null,
	turnState: null,
	createdAtMs: 1_000,
	...change,
});
const listed = (attemptId: string) => ({ agentId: "agent-1", attemptId, cause: "overloaded" as const });

function repairs(
	page: Pick<AgentTimelinePageV1, "latestFailure" | "recovery">,
	state: "waiting" | "error",
	fault?: ReturnType<typeof listed>,
) {
	useAgentAttention.setState({
		displayStates: { "agent-1": state },
		recoveryFaults: fault ? { "agent-1": fault } : {},
	});
	return renderHook(() => useChatRepairs("agent-1", page)).result.current.repairs;
}

describe("useChatRepairs", () => {
	afterEach(() => {
		cleanup();
		refresh.mockClear();
	});

	it("names the wait its backend listed for that failure", () => {
		const fault = listed("attempt-2");
		expect(repairs({ latestFailure: failure(), recovery: attempt() }, "waiting", fault)).toEqual({ atMs: 16_000, fault });
		expect(refresh).not.toHaveBeenCalled();
	});

	it("asks for the list at once when a new attempt isn't on it, and never shows an earlier one's wait", () => {
		expect(repairs({ latestFailure: failure(), recovery: attempt() }, "waiting", listed("attempt-1"))).toEqual({});
		expect(refresh).toHaveBeenCalledTimes(1);
	});

	it("says nothing of an error that stands, or of another kind of failure", () => {
		expect(repairs({ latestFailure: failure(), recovery: null }, "error")).toBeUndefined();
		expect(repairs({ latestFailure: failure(), recovery: attempt({ stopped: { kind: "exhausted" } }) }, "error")).toBeUndefined();
		expect(repairs({ latestFailure: failure("usage_limit"), recovery: attempt() }, "waiting")).toBeUndefined();
		expect(repairs({ latestFailure: null, recovery: null }, "waiting")).toBeUndefined();
		expect(refresh).not.toHaveBeenCalled();
	});
});
