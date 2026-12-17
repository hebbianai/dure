// @vitest-environment jsdom

import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentRuntimeRepair } from "@/components/agents/chat/useAgentRuntimeRepair";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({ resume: vi.fn() }));
vi.mock("@/lib/agents/agentRuntimeTransitionAction", () => ({
	resumeAgentRuntimeRepair: mocks.resume,
}));

const repair = {
	operationId: "switch-1",
	providerCode: "codex_app_server_credential_unavailable",
	routeAuthority: testDureBackendRouteAuthority("local", "backend-1"),
};
const park = (operationId = repair.operationId) =>
	useStore.setState({
		agentRuntimeRepair: { "agent-1": { ...repair, operationId } },
	});

beforeEach(() => {
	mocks.resume.mockReset();
	park();
});
afterEach(() => useStore.setState({ agentRuntimeRepair: {} }));

describe("an Agent's runtime change that did not start it", () => {
	it("offers nothing while no change is parked", () => {
		useStore.setState({ agentRuntimeRepair: {} });
		const { result } = renderHook(() => useAgentRuntimeRepair("agent-1"));
		expect(result.current).toBeUndefined();
	});

	it("resumes exactly the parked change and shows it running until it settles", async () => {
		let settle!: () => void;
		mocks.resume.mockImplementation(
			() => new Promise<void>((resolve) => (settle = resolve)),
		);
		const { result } = renderHook(() => useAgentRuntimeRepair("agent-1"));
		expect(result.current).toMatchObject({
			providerCode: repair.providerCode,
			resuming: false,
		});
		await act(async () => result.current!.resume());
		expect(mocks.resume).toHaveBeenCalledWith("agent-1", repair);
		expect(result.current!.resuming).toBe(true);
		await act(async () => {
			settle();
			useStore.setState({ agentRuntimeRepair: {} });
		});
		expect(result.current).toBeUndefined();
	});

	it("says why a Resume did not restart it, until the change it names goes", async () => {
		mocks.resume.mockImplementation(async () => {
			// The failed repair parked again under its own operation.
			park("repair-2");
			throw new DureBackendRequestError(
				"agent_runtime_repair_required",
				"The provider did not start on the account it used before.",
				{ kind: "operation", disposition: "terminal" },
			);
		});
		const { result } = renderHook(() => useAgentRuntimeRepair("agent-1"));
		await act(async () => result.current!.resume());
		expect(result.current).toMatchObject({
			resuming: false,
			failure: {
				message: "The provider did not start on the account it used before.",
				detail: "agent_runtime_repair_required",
			},
		});
		act(() => useStore.setState({ agentRuntimeRepair: {} }));
		act(() => park("switch-3"));
		expect(result.current?.failure).toBeUndefined();
	});

	it("keeps no failure from a Resume whose change was no longer parked", async () => {
		mocks.resume.mockImplementation(async () => {
			// Another surface resumed it first: the record is gone.
			useStore.setState({ agentRuntimeRepair: {} });
			throw new Error("client_agent_runtime_transition_conflict");
		});
		const { result } = renderHook(() => useAgentRuntimeRepair("agent-1"));
		await act(async () => result.current!.resume());
		expect(result.current).toBeUndefined();
		act(() => park("switch-2"));
		expect(result.current?.failure).toBeUndefined();
	});
});
