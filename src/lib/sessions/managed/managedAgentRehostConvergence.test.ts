// @vitest-environment jsdom

import { afterEach, expect, it, vi } from "vitest";
import { managedAgentFixture } from "@/test/agentFixtures";
import { applyingRestartFixture } from "@/test/managedRehostFixtures";

afterEach(() => vi.restoreAllMocks());

it("two windows pressing together continue one operation and only its winner publishes", async () => {
	const agent = managedAgentFixture();
	const presentation = applyingRestartFixture(agent, Date.now() - 30_000)[
		agent.id
	]!;
	const inspectExact = vi.fn().mockResolvedValue({
		...presentation,
		state: "stable",
		agentId: agent.id,
		interactionProfile: "native_cli",
		sessionId: "session-1",
		workspaceId: "workspace-1",
	});
	const publish = vi.fn().mockResolvedValue({ sessionId: "replacement" });
	const reconcile = vi
		.fn()
		.mockResolvedValueOnce({
			outcome: "replaced",
			operationId: "held-1",
			sourceSessionId: "session-1",
		})
		.mockRejectedValue(
			"hmux_recovery_busy: another process owns this operation",
		);
	const start = vi.fn();
	// Each WebView has its own module state and store. Only the native
	// operation lock arbitrates between them.
	async function openWindow() {
		vi.resetModules();
		const { finishManagedAgentRehost } = await import(
			"./managedAgentRehostConvergence"
		);
		const { useStore } = await import("@/store");
		const runtime = await import("@/lib/ipc/dureAgentRuntime");
		const { hmux } = await import("@/lib/ipc/hmux");
		const projector = await import("@/lib/agents/agentRuntimeStoreProjector");
		useStore.setState({
			agents: [agent],
			agentRuntimeLaunchPresentation: { [agent.id]: presentation },
		});
		const client = runtime.createDureAgentRuntimeClient();
		vi.spyOn(runtime, "createDureAgentRuntimeClient").mockReturnValue({
			...client,
			inspect: vi.fn(),
			inspectExact,
			reconcileNativeRehost: publish,
		});
		vi.spyOn(hmux, "reconcileManagedRecovery").mockImplementation(reconcile);
		vi.spyOn(hmux, "executeRecovery").mockImplementation(start);
		vi.spyOn(projector, "projectAgentRuntimeTransition").mockReturnValue(
			presentation,
		);
		return () => finishManagedAgentRehost(agent, presentation);
	}
	const first = await openWindow();
	const second = await openWindow();
	await Promise.all([first(), second()]);
	expect(reconcile).toHaveBeenCalledTimes(2);
	for (const [request] of reconcile.mock.calls)
		expect(request).toEqual({
			recoveryId: "held-1",
			sessionId: "session-1",
			workspaceId: "workspace-1",
		});
	expect(inspectExact).toHaveBeenCalledTimes(3);
	expect(publish).toHaveBeenCalledOnce();
	expect(start).not.toHaveBeenCalled();
}, 20_000);
