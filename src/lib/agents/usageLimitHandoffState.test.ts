import { expect, it } from "vitest";
import { usageLimitHandoffState as state } from "./usageLimitHandoffState";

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
	state.settle(first, { kind: "completed", continues: true });
	expect(state.read(agentId, 10)?.result).toEqual({ kind: "pending" });
	state.settle(recovery, { kind: "completed", continues: true });
	expect(state.read(agentId, 10)?.result).toEqual({ kind: "completed", continues: true });
	expect(state.begin(agentId, 10)).toBeUndefined();
});

it("keeps a newer failure visible when an older transition settles late", () => {
	const agentId = "handoff-state-successor";
	const first = state.begin(agentId, 10)!;
	const second = state.begin(agentId, 20)!;
	state.settle(second, { kind: "failed", error: "new failure" });
	const revision = state.revision();
	state.settle(first, { kind: "completed", continues: true });
	expect(state.revision()).toBe(revision);
	expect(state.read(agentId, 20)?.result).toEqual({
		kind: "failed",
		error: "new failure",
	});
	expect(state.begin(agentId, 10)).toBeUndefined();
	expect(state.begin(agentId, 10)).toBeUndefined();
	expect(state.read(agentId, 30)).toBeUndefined();
});

it("answers a failure whose attempt ended in an error once the agent runs where it asked, and only there", () => {
	const agentId = "handoff-state-arrived";
	const target = { provider: "codex", credentialId: "next" };
	const attempt = state.begin(agentId, 10, target)!;
	state.arrived(agentId, target);
	expect(state.read(agentId, 10)?.result).toEqual({ kind: "pending" });
	state.settle(attempt, { kind: "failed", error: "under way" });
	state.arrived(agentId, { provider: "claude", credentialId: "next" });
	state.arrived(agentId, { provider: "codex", credentialId: "other" });
	expect(state.read(agentId, 10)?.result).toEqual({
		kind: "failed",
		error: "under way",
	});
	state.arrived(agentId, target);
	expect(state.read(agentId, 10)?.result).toEqual({
		kind: "completed",
		continues: false,
	});
	expect(state.begin(agentId, 10, target)).toBeUndefined();
});

it("leaves an attempt that named no target, and a newer failure's, as they ended", () => {
	const agentId = "handoff-state-no-target";
	const target = { provider: "codex", credentialId: "next" };
	state.settle(state.begin(agentId, 10)!, { kind: "failed", error: "no target" });
	state.arrived(agentId, target);
	expect(state.read(agentId, 10)?.result.kind).toBe("failed");
	const older = state.begin(agentId, 15, target)!;
	state.settle(state.begin(agentId, 20)!, { kind: "failed", error: "newer" });
	state.settle(older, { kind: "failed", error: "older" });
	state.arrived(agentId, target);
	expect(state.read(agentId, 20)?.result).toEqual({ kind: "failed", error: "newer" });
});
