// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentHostBuildReads } from "@/components/agents/useAgentUpdate";
import {
	readAgentHostBuilds,
	readAgentHostBuildsAtPass,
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
	readAgentHostBuildsAtPass: vi.fn(),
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

beforeEach(() => {
	release(null);
	resetAgentUpdateRunForTest();
});
afterEach(() => {
	cleanup();
	vi.mocked(readAgentHostBuilds).mockClear();
	vi.mocked(readAgentHostBuildsAtPass).mockClear();
});

describe("when the main window asks for Update agents' reads", () => {
	it("hands each watch pass to the reads once a backend's release is known", () => {
		renderHook(() => useAgentHostBuildReads());
		expect(readAgentHostBuildsAtPass).not.toHaveBeenCalled();

		act(() => release("0.2.150"));
		act(watchPass);
		act(() => release("0.2.151"));

		expect(vi.mocked(readAgentHostBuildsAtPass).mock.calls).toEqual([
			["local", "0.2.150"],
			["local", "0.2.150"],
			["local", "0.2.151"],
		]);
		expect(readAgentHostBuilds).not.toHaveBeenCalled();
	});

	it("reads when the list opens, not when it closes", () => {
		release("0.2.150");
		renderHook(() => useAgentHostBuildReads());

		act(openAgentUpdate);
		act(closeAgentUpdate);

		expect(vi.mocked(readAgentHostBuilds).mock.calls).toEqual([["local"]]);
	});
});
