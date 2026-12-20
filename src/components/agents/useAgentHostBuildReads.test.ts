// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentHostBuildReads } from "@/components/agents/useAgentUpdate";
import {
	readAgentHostBuilds,
	useAgentHostBuildStore,
} from "@/lib/agents/agentHostBuildRead";
import {
	closeAgentUpdate,
	openAgentUpdate,
	resetAgentUpdateRunForTest,
} from "@/lib/agents/agentUpdateRun";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";

vi.mock("@/lib/agents/agentHostBuildRead", async (importActual) => ({
	...(await importActual<typeof import("@/lib/agents/agentHostBuildRead")>()),
	readAgentHostBuilds: vi.fn(async () => {}),
}));

function release(version: string | null) {
	useBackendCompatibilityStore.setState({
		localBackend:
			version === null
				? null
				: { profileId: "local", remote: null, kind: "current", version },
	});
}

/** One pass of the backend watch, which finds the same profiles again. */
const watchPass = () =>
	useBackendCompatibilityStore.setState({ profiles: [] });

const reads = () => vi.mocked(readAgentHostBuilds).mock.calls.length;

beforeEach(() => {
	release(null);
	useAgentHostBuildStore.setState({ backends: {} });
	resetAgentUpdateRunForTest();
});
afterEach(() => {
	cleanup();
	vi.mocked(readAgentHostBuilds).mockClear();
});

describe("when Update agents reads its agents' Hosts", () => {
	it("reads once a backend's release is known and when it changes, not at every watch pass", () => {
		renderHook(() => useAgentHostBuildReads());
		expect(reads()).toBe(0);

		act(() => release("0.2.150"));
		expect(vi.mocked(readAgentHostBuilds).mock.calls).toEqual([["local"]]);

		act(watchPass);
		act(watchPass);
		expect(reads()).toBe(1);

		act(() => release("0.2.151"));
		expect(reads()).toBe(2);
	});

	it("reads a backend whose last read failed again at the next watch pass", () => {
		release("0.2.150");
		renderHook(() => useAgentHostBuildReads());
		expect(reads()).toBe(1);

		act(() =>
			useAgentHostBuildStore.setState({
				backends: { local: { agents: {}, failed: true } },
			}),
		);
		expect(reads()).toBe(1);
		act(watchPass);
		expect(reads()).toBe(2);
	});

	it("reads when the list opens", () => {
		release("0.2.150");
		renderHook(() => useAgentHostBuildReads());
		expect(reads()).toBe(1);

		act(openAgentUpdate);
		expect(reads()).toBe(2);
		act(closeAgentUpdate);
		expect(reads()).toBe(2);
	});
});
