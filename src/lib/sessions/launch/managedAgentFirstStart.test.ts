import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Agent, AgentRuntimeBindingV1 } from "@/types";

const mocks = vi.hoisted(() => ({
	begin: vi.fn(),
}));

vi.mock("@/lib/sessions/launch/managedRuntimeEnsure", () => ({
	beginManagedRuntimeEnsure: mocks.begin,
}));
vi.mock("@/lib/sessions/managed/managedAgentRuntime", () => ({
	MANAGED_BOOTSTRAP_GEOMETRY: { columns: 120, rows: 30 },
}));

import {
	managedAgentAwaitsFirstStart,
	startManagedAgentFirstSession,
} from "@/lib/sessions/launch/managedAgentFirstStart";
import { useStore } from "@/store";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";

const sshBinding = {
	schemaVersion: 1,
	runtime: "hmux_managed_v1",
	source: "ssh",
	hostId: "host-1",
	sessionId: "agent-1",
	workspaceId: "project-1",
	createIdempotencyKey: "create-1",
	commandBridgeNonce: "bridge-1",
} as const satisfies AgentRuntimeBindingV1;

function agentWith(runtimeBinding?: AgentRuntimeBindingV1): Agent {
	return agentFixture({
		id: "agent-1",
		sessionId: "agent-1",
		sessionKind: "ssh",
		worktreePath: "/srv/repo/.worktrees/agent-1",
		runtimeBinding,
	});
}

const neverStarted = agentWith(sshBinding);
const started = agentWith({ ...sshBinding, stopFence: stopFenceFixture() });

describe("an Agent whose session was never created", () => {
	beforeEach(() => {
		mocks.begin.mockReset();
		useStore.setState({ agents: [] });
	});

	it.each([
		["an SSH binding without a Host generation", true, neverStarted],
		["an SSH binding with its Host generation", false, started],
		[
			"a local binding, which replays its own create",
			false,
			agentWith(managedBindingFixture()),
		],
		[
			"a standalone binding",
			false,
			agentWith({
				schemaVersion: 1,
				runtime: "hmux_standalone_v1",
				source: "local",
				hostId: "local",
				sessionId: "s",
				workspaceId: "w",
			}),
		],
		["no binding", false, agentWith(undefined)],
	])("%s awaits a first start: %s", (_name, awaits, agent) => {
		expect(managedAgentAwaitsFirstStart(agent)).toBe(awaits);
	});

	it("starts the registered Agent through its binding's adapter, with Add Agent's geometry", async () => {
		useStore.setState({ agents: [neverStarted] });
		let commit!: () => void;
		mocks.begin.mockReturnValue({
			source: "ssh",
			receipt: new Promise<void>((resolve) => {
				commit = resolve;
			}),
		});

		const start = startManagedAgentFirstSession(neverStarted.id);
		let settled = false;
		void start.then(() => {
			settled = true;
		});
		await Promise.resolve();
		expect(mocks.begin).toHaveBeenCalledExactlyOnceWith(neverStarted, {
			columns: 120,
			rows: 30,
		});
		expect(settled).toBe(false);
		commit();
		await expect(start).resolves.toBe(true);
		expect(useStore.getState().agents).toEqual([neverStarted]);
	});

	it("reports the start's failure", async () => {
		useStore.setState({ agents: [neverStarted] });
		const missingCli = new Error("claude is not installed on the Host");
		mocks.begin.mockReturnValue({
			source: "ssh",
			receipt: Promise.reject(missingCli),
		});

		await expect(startManagedAgentFirstSession(neverStarted.id)).rejects.toBe(
			missingCli,
		);
	});

	it.each([
		["a session that was already created", [started]],
		["an Agent that is gone", []],
	])("starts nothing for %s", async (_name, agents) => {
		useStore.setState({ agents });
		await expect(startManagedAgentFirstSession("agent-1")).resolves.toBe(false);
		expect(mocks.begin).not.toHaveBeenCalled();
	});
});
