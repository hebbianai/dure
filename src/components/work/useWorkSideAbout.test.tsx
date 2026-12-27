// @vitest-environment jsdom
// What About reads of this computer's backend while that starts (#4418).
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useAgentMarkedState, useAgentShownState } from "@/components/team/useAgentNow";
import { useWorkSideAboutLaunch, useWorkSideAboutSummary, useWorkSideAgentRunState } from "@/components/work/useWorkSideAbout";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { NO_PREVIOUS_BACKEND, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { useStore } from "@/store";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";

const mocks = vi.hoisted(() => ({ readWorkClaims: vi.fn() }));
vi.mock("@/lib/ipc/dureWorkClaims", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureWorkClaims")>()),
	readWorkClaims: mocks.readWorkClaims,
}));

const agent = managedAgentFixture({ runtimeBinding: managedBindingFixture({ backendProfileId: "local" }) });
const tell = (start: "starting" | "failed" | "up" | null) =>
	act(async () => usePreviousBackendStore.setState({ shown: { ...NO_PREVIOUS_BACKEND, start } }));

beforeEach(() => {
	useStore.setState({
		agents: [agent],
		projects: [{ id: agent.projectId, name: "dure", path: "/repo", kind: "local", isRepo: true }],
	});
});
afterEach(async () => {
	cleanup();
	useAgentAttention.setState(useAgentAttention.getInitialState(), true);
	await tell(null);
});

it("reads the claimed task again once the backend is up", async () => {
	mocks.readWorkClaims.mockRejectedValueOnce(new Error("not started yet"));
	mocks.readWorkClaims.mockResolvedValue({
		complete: true,
		claims: [{
			schemaVersion: 1, claimedAtMs: 1, updatedAtMs: 2,
			claim: { repository: "/repo/.git", holder: "h", sessionId: agent.sessionId, note: "Write the notes", paths: [] },
		}],
	});
	await tell("starting");
	const summary = renderHook(() => useWorkSideAboutSummary(agent));
	await act(async () => {});
	expect(summary.result.current).toBeUndefined();
	await tell("up");
	await waitFor(() => expect(summary.result.current).toBe("Write the notes"));
	expect(mocks.readWorkClaims).toHaveBeenCalledTimes(2);
});

it("lets nobody choose a model before the backend is up, and leaves the choice when that one can't say what runs", async () => {
	await tell("starting");
	const launch = renderHook(() => useWorkSideAboutLaunch(agent));
	const model = () => launch.result.current.facts.model;
	for (const start of ["starting", "failed"] as const) {
		await tell(start);
		expect([model()?.display, model()?.editable]).toEqual(["—", false]);
	}
	// Nothing answers the read here, so it fails also now.
	await tell("up");
	await waitFor(() => expect(model()?.editable).toBe(true));
});

it("offers to continue an ended agent all along, and its row calls it exited only once the backend said that it doesn't rest", async () => {
	useAgentAttention.setState({ displayStates: { [agent.id]: "exited" }, recoveryUnknown: { [agent.id]: true } });
	const run = renderHook(() => useWorkSideAgentRunState(agent));
	const row = renderHook(() => useAgentShownState(agent.id));
	// Nothing tells this window of the start: as before.
	expect([run.result.current, row.result.current]).toEqual(["ended", "exited"]);
	const mark = renderHook(() => useAgentMarkedState(agent.id));
	for (const start of ["starting", "failed", "up"] as const) {
		await tell(start);
		expect([run.result.current, row.result.current]).toEqual(["ended", "unknown"]);
		// A dot would say that it stopped.
		expect(mark.result.current).toBeUndefined();
	}
	act(() => useAgentAttention.setState({ recoveryUnknown: {} }));
	expect([run.result.current, row.result.current]).toEqual(["ended", "exited"]);
	expect(mark.result.current).toBe("exited");
});
