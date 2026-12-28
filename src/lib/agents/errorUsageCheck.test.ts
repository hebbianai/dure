import { beforeEach, expect, it, vi } from "vitest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

const check = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("@/lib/ipc", () => ({ antigravityUsageCheckAfterError: check }));

import { createErrorUsageCheck } from "./errorUsageCheck";

const agent = (id: string, patch: Partial<Agent> = {}) =>
	agentFixture({ id, provider: "antigravity", sessionId: `session-${id}`, ...patch });
const failed = (
	attentionId: string,
	more: Partial<HmuxAgentRuntimeState> = {},
): HmuxAgentRuntimeState => ({
	lifecycle: "running",
	activity: "waiting",
	attention: "error",
	terminalEpoch: "epoch-1",
	revision: "1",
	observedThroughOutputSeq: "1",
	source: "provider_event",
	turnCompletedCount: "0",
	attentionId,
	...more,
});

beforeEach(() => check.mockClear());

it("asks once for agents that stop together, and again only for a new error", () => {
	const look = createErrorUsageCheck();
	const agents = [agent("a"), agent("b")];
	const both = { "session-a": failed("1"), "session-b": failed("7") };
	look(agents, [], both);
	look(agents, [], both);
	expect(check).toHaveBeenCalledTimes(1);
	// Its error out of sight for a moment is still the same one.
	look(agents, [], {});
	look(agents, [], both);
	expect(check).toHaveBeenCalledTimes(1);
	look(agents, [], { ...both, "session-b": failed("8") });
	expect(check).toHaveBeenCalledTimes(2);
});

it("asks for nothing where usage says nothing more", () => {
	const look = createErrorUsageCheck();
	const server = { id: "remote", name: "remote", path: "/repo", kind: "ssh" as const, sshHostId: "build", isRepo: true };
	look(
		[
			agent("a", { provider: "claude" }),
			agent("b"),
			agent("c"),
			agent("d"),
			agent("e", { projectId: server.id }),
		],
		[server],
		{
			"session-a": failed("1"),
			"session-b": failed("2", { turnFailure: "usage_limit" }),
			"session-c": failed("3", { attention: "none" }),
			"session-d": failed("4", { lifecycle: "exited" }),
			"session-e": failed("5"),
		},
	);
	expect(check).not.toHaveBeenCalled();
});
