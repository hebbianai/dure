import { expect, it } from "vitest";
import {
	usageLimitHandoffState as state,
	switchResume,
} from "./usageLimitHandoffState";

it("permits explicit recovery after failure and deduplicates pending manual attempts", () => {
	const agentId = "handoff-state-recovery";
	const first = state.begin(agentId, 10)!;
	expect(state.begin(agentId, 10)).toBeUndefined();
	expect(state.begin(agentId, 10)).toBeUndefined();
	state.settle(first, { kind: "failed", error: "account unavailable" });
	expect(state.read(agentId, 10)?.result).toEqual({
		kind: "failed",
		error: "account unavailable",
	});
	const recovery = state.begin(agentId, 10)!;
	expect(recovery).toBeDefined();
	expect(state.begin(agentId, 10)).toBeUndefined();
	state.settle(first, { kind: "completed", outcome: { toName: "obsolete" } });
	expect(state.read(agentId, 10)?.result).toEqual({ kind: "pending" });
	state.settle(recovery, { kind: "completed", outcome: { toName: "replacement" } });
	expect(state.read(agentId, 10)?.result).toEqual({
		kind: "completed",
		outcome: { toName: "replacement" },
	});
	expect(state.begin(agentId, 10)).toBeUndefined();
});

it("keeps a newer failure visible when an older transition settles late", () => {
	const agentId = "handoff-state-successor";
	const first = state.begin(agentId, 10)!;
	const second = state.begin(agentId, 20)!;
	state.settle(second, { kind: "failed", error: "new failure" });
	const revision = state.revision();
	state.settle(first, { kind: "completed", outcome: { toName: "old account" } });
	expect(state.revision()).toBe(revision);
	expect(state.read(agentId, 20)?.result).toEqual({
		kind: "failed",
		error: "new failure",
	});
	expect(state.begin(agentId, 10)).toBeUndefined();
	expect(state.begin(agentId, 10)).toBeUndefined();
	expect(state.read(agentId, 30)).toBeUndefined();
});

it("counts a stopped turn as continued only when the completed switch says it tells the new conversation", () => {
	const told = { continuesTurnStoppedBy: "rate_limit" };
	expect(switchResume({ kind: "completed", runtime: told })).toEqual({
		resume: "accepted",
	});
	expect(switchResume({ kind: "completed", runtime: {} })).toEqual({});
	expect(switchResume({ kind: "completed" })).toEqual({});
	expect(switchResume({ kind: "scheduled", runtime: told })).toEqual({});
});
